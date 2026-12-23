//! Every token spent across Claude, Codex, Antigravity and Gemini, read from
//! the apps' own logs on this Mac and on servers, plus provider APIs.

use super::activity::with_icon;
use super::charts::{self, *};
use super::el::*;
use super::form::*;
use super::parts::*;
use super::screen::{Screen, Ui};
use super::sheets::{disclosure, Close};
use super::style::*;
use super::token_sheets::{ConnectSheet, PlanSheet, RenameSheet};
use crate::cal;
use crate::defaults;
use crate::desk;
use crate::fmt::{self, plural};
use crate::store::Store;
use crate::sys;
use crate::tokens::format as f;
use crate::tokens::{
    moment, Agg, Dashboard, Filter, Group, Import, Metric, OfficialSource, Range, Remote, Row,
    Session, Slice, Source, Subscription, TokenStore, BACKGROUND_SECS,
};
use crate::with;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Figures that only change with the data or the filters, not the pointer.
struct Figures {
    dashboard: Rc<Dashboard>,
    choice: (Range, Group, Metric, Filter),
    slice: Slice,
    /// Every account's use in the range, whatever the filter.
    by_account: BTreeMap<usize, Agg>,
    daily_tokens: Vec<f64>,
    daily_cost: Vec<f64>,
    machines: Vec<usize>,
    accounts: Vec<usize>,
}

pub struct TokensPage {
    store: Rc<Store>,
    tokens: Rc<TokenStore>,
    ui: Rc<Ui>,
    filter: Cell<Filter>,
    all_rows: Cell<bool>,
    as_table: Cell<bool>,
    show_unplanned: Rc<Cell<bool>>,
    figures: RefCell<Option<Rc<Figures>>>,
    present: Box<dyn Fn(Rc<dyn Screen>)>,
    close: Close,
}

const RANGE: &str = "tokens.range";
const GROUP: &str = "tokens.group";
const METRIC: &str = "tokens.metric";

fn saved<T>(key: &str, parse: impl Fn(&str) -> Option<T>, or: T) -> T {
    defaults::string(key).and_then(|s| parse(&s)).unwrap_or(or)
}

impl TokensPage {
    pub fn new(
        store: &Rc<Store>,
        ui: &Rc<Ui>,
        present: impl Fn(Rc<dyn Screen>) + 'static,
        close: Close,
    ) -> Rc<TokensPage> {
        Rc::new(TokensPage {
            store: store.clone(),
            tokens: store.tokens.clone(),
            ui: ui.clone(),
            filter: Cell::default(),
            all_rows: Cell::default(),
            as_table: Cell::default(),
            show_unplanned: Rc::default(),
            figures: RefCell::default(),
            present: Box::new(present),
            close,
        })
    }

    fn save(&self, key: &'static str, value: &str) {
        defaults::set_string(key, value);
        self.ui.redraw();
    }

    fn set_filter(&self, f: Filter) {
        self.filter.set(f);
        self.ui.redraw();
    }

    /// The filter without choices that no longer exist or fit together.
    fn valid_filter(&self, d: &Dashboard) -> Filter {
        let mut v = self.filter.get();
        v.platform = v.platform.filter(|p| *p < d.platforms.len());
        v.machine = v.machine.filter(|m| *m < d.machines.len());
        v.account = v.account.filter(|a| {
            let Some(a) = d.accounts.get(*a) else {
                return false;
            };
            v.platform.is_none_or(|p| d.platforms[p].id == a.platform)
        });
        v
    }

    fn figures(&self, d: &Rc<Dashboard>) -> Rc<Figures> {
        let choice = (
            saved(RANGE, Range::parse, Range::Month),
            saved(GROUP, Group::parse, Group::Provider),
            saved(METRIC, Metric::parse, Metric::Tokens),
            self.valid_filter(d),
        );
        if let Some(v) = self.figures.borrow().as_ref() {
            if Rc::ptr_eq(&v.dashboard, d) && v.choice == choice {
                return v.clone();
            }
        }
        let (range, group, metric, filter) = choice;
        let used = |pick: fn(&crate::tokens::Fact) -> usize, count: usize| -> Vec<usize> {
            let mut seen = vec![false; count];
            for f in &d.facts {
                if let Some(s) = seen.get_mut(pick(f)) {
                    *s = true;
                }
            }
            (0..count).filter(|i| seen[*i]).collect()
        };
        let mut accounts = used(|f| f.account, d.accounts.len());
        if let Some(p) = filter.platform {
            accounts.retain(|a| d.accounts[*a].platform == d.platforms[p].id);
        }
        accounts.sort_by(|a, b| sys::compare_names(&d.accounts[*a].label, &d.accounts[*b].label));
        let by_account = d.slice(range, Group::Account, Metric::Cost, Filter::default());
        let v = Rc::new(Figures {
            dashboard: d.clone(),
            choice,
            slice: d.slice(range, group, metric, filter),
            by_account: by_account.rows.into_iter().map(|r| (r.id, r.agg)).collect(),
            daily_tokens: d.daily(Metric::Tokens, filter),
            daily_cost: d.daily(Metric::Cost, filter),
            machines: used(|f| f.machine, d.machines.len()),
            accounts,
        });
        *self.figures.borrow_mut() = Some(v.clone());
        v
    }

    /// Lets go of everything computed; opening the page again starts afresh.
    pub fn release(&self) {
        *self.figures.borrow_mut() = None;
    }

    pub fn view(self: &Rc<Self>) -> El {
        let tokens = &self.tokens;
        if let Some(d) = tokens.dashboard() {
            return scroll(self.page(&d));
        }
        if let Some(err) = tokens.last_error() {
            return unavailable(
                "exclamationmark.triangle",
                "Can't Read Token Usage",
                &err,
                button("Try Again", with!(tokens => move || tokens.retry())),
            );
        }
        column(
            10.0,
            Align::Center,
            vec![spinner(), text("Reading your logs…").color(SECONDARY)],
        )
        .centered()
    }

    fn page(self: &Rc<Self>, d: &Rc<Dashboard>) -> El {
        let v = self.figures(d);
        let s = &v.slice;
        let group = v.choice.1;
        let mut head = vec![self.header(d)];
        head.extend(self.notices(d));
        head.push(heading("Right now"));
        form(vec![
            section(vec![live(d)]).header(column(20.0, Align::Start, head)),
            section(vec![summary(d, s)]).header(self.controls(d, &v)),
            section(self.over_time(d, &v)).header(self.chart_header(&v)),
            section(self.breakdown(d, &v)).titled(format!("By {}", group.title().to_lowercase())),
            section(mix(s)).titled("Token mix"),
            section(self.activity(d, &v)).titled("Activity"),
            section(self.subscriptions(d, &v))
                .titled("Subscriptions")
                .wide_note("API value is what the same tokens would cost at each provider's list prices. Plans are prorated by day."),
            section(sessions(d, s)).titled("Top sessions"),
            section(insights(d, &v)).titled("Insights"),
            section(self.data(d)).titled("Data").wide_note("Dial reads the transcripts Claude Code, Claude Desktop, Codex, Antigravity and Gemini CLI keep on this Mac and on your servers, and keeps what it has read even after the apps delete old logs. Personal plans have no usage history API; connect an Admin API key to add an organization's API usage."),
        ])
    }

    // Header

    fn header(self: &Rc<Self>, d: &Dashboard) -> El {
        let tokens = &self.tokens;
        let sync = match tokens.sync_text() {
            Some(doing) => row(
                8.0,
                Align::Center,
                vec![
                    text(doing)
                        .font(SMALL)
                        .color(SECONDARY)
                        .lines(1)
                        .max_width(220.0, Align::End),
                    spinner(),
                ],
            ),
            None => icon_button(
                &self.ui,
                "arrow.clockwise",
                "Read new logs, servers and connected APIs",
                false,
                with!(tokens => move || tokens.sync()),
            ),
        };
        let euros = d.currency == "EUR";
        let me = self;
        let menu = with!(me, tokens => move || {
            let currency = |title: &str, code: &'static str, on: bool| {
                item(title, with!(tokens => move || tokens.set_currency(code))).checked(on)
            };
            vec![
                item("Export CSV…", with!(tokens => move || {
                    if let Some(path) = desk::save_csv() {
                        tokens.export_csv(path);
                    }
                })),
                item("Import Claude Spend Report…", with!(me => move || me.import_csv())),
                MenuItem::Separator,
                MenuItem::Sub {
                    title: "Show Costs In".into(),
                    items: vec![
                        currency("US Dollars ($)", "USD", !euros),
                        currency("Euros (€)", "EUR", euros),
                    ],
                },
                MenuItem::Separator,
                item("Re-read All Logs", with!(tokens => move || tokens.reread_everything())),
                item("Show Data in Finder", || {
                    desk::reveal(&format!("{}/.dial/tokens", crate::client::home()));
                }),
            ]
        });
        let mut parts = Vec::new();
        if let Some(day) = cal::parse_day(&d.first_day).filter(|_| d.totals.tokens > 0) {
            parts.push(format!("Since {} {}", f::day_short(day), cal::civil(day).0));
        }
        parts.push(format!("{} active days", d.totals.active_days));
        parts.push(format!("{} tokens", f::tokens(d.totals.tokens)));
        page_header(
            vec![page_title("Tokens & Cost")],
            text(parts.join(" · ")).color(SECONDARY).lines(1),
            vec![sync.pad(0.0, 0.0, 0.0, 4.0), more_menu("More", menu)],
        )
    }

    fn import_csv(&self) {
        if let Some(path) = desk::pick_csv() {
            self.tokens.import_csv(&path);
        }
    }

    fn notices(&self, d: &Dashboard) -> Vec<El> {
        let store = &self.store;
        let stale = d
            .remotes
            .iter()
            .filter(|r| !r.ok && !r.disabled && r.too_old());
        stale
            .map(|r| {
                let name = r.name.clone();
                notice(
                    "arrow.down.circle",
                    SECONDARY,
                    &format!("Update dial on {name} to keep its usage up to date."),
                    Some(button(
                        "Update",
                        with!(store => move || store.install_remote(&name)),
                    )),
                )
            })
            .collect()
    }

    // Filters

    fn controls(self: &Rc<Self>, d: &Dashboard, v: &Figures) -> El {
        let me = self;
        let (range, _, _, filter) = v.choice;
        let ranges = segments(
            "Range",
            Range::ALL.iter().map(|r| r.short()).collect(),
            Range::ALL.iter().position(|r| *r == range).unwrap_or(0),
            with!(me => move |i| me.save(RANGE, Range::ALL[i].id())),
        );
        let choices = |all: &str, some: Vec<(usize, String)>| {
            let mut out = vec![(Some(usize::MAX), all.to_string()), (None, String::new())];
            out.extend(some.into_iter().map(|(i, s)| (Some(i), s)));
            out
        };
        let menu =
            |label, options, current: Option<usize>, apply: fn(&mut Filter, Option<usize>)| {
                picker(
                    label,
                    options,
                    &Some(current.unwrap_or(usize::MAX)),
                    with!(me => move |picked: Option<usize>| {
                        let mut f = me.filter.get();
                        apply(&mut f, picked.filter(|i| *i != usize::MAX));
                        me.set_filter(f);
                    }),
                )
                .small()
            };
        let platforms = d.platforms.iter().map(|p| p.name.clone()).enumerate();
        let accounts = v
            .accounts
            .iter()
            .map(|i| (*i, d.accounts[*i].label.clone()));
        let mut line = vec![
            menu(
                "Provider",
                choices("All providers", platforms.collect()),
                filter.platform,
                |f, v| f.platform = v,
            ),
            menu(
                "Account",
                choices("All accounts", accounts.collect()),
                filter.account,
                |f, v| f.account = v,
            ),
        ];
        if v.machines.len() > 1 {
            let machines = v.machines.iter().map(|i| (*i, d.name(Group::Machine, *i)));
            line.push(menu(
                "Machine",
                choices("All machines", machines.collect()),
                filter.machine,
                |f, v| f.machine = v,
            ));
        }
        line.push(spacer(0.0));
        if !filter.is_empty() {
            line.push(
                button(
                    "Clear Filters",
                    with!(me => move || me.set_filter(Filter::default())),
                )
                .link()
                .small(),
            );
        }
        column(
            10.0,
            Align::Start,
            vec![
                ranges.max_width(380.0, Align::Center),
                row(6.0, Align::Center, line),
            ],
        )
    }

    // Over time

    fn chart_header(self: &Rc<Self>, v: &Figures) -> El {
        let me = self;
        let (_, group, metric, _) = v.choice;
        let table = self.as_table.get();
        let groups = Group::ALL
            .iter()
            .map(|g| (*g, format!("By {}", g.title().to_lowercase())))
            .collect();
        row(
            8.0,
            Align::Center,
            vec![
                heading("Over time"),
                spacer(8.0),
                segments(
                    "Measure",
                    Metric::ALL.iter().map(|m| m.title()).collect(),
                    Metric::ALL.iter().position(|m| *m == metric).unwrap_or(0),
                    with!(me => move |i| me.save(METRIC, Metric::ALL[i].id())),
                )
                .small()
                .natural(),
                picker(
                    "Group by",
                    groups,
                    &group,
                    with!(me => move |g: Group| me.save(GROUP, g.id())),
                )
                .small(),
                icon_button(
                    &self.ui,
                    if table {
                        "chart.bar.xaxis"
                    } else {
                        "tablecells"
                    },
                    if table {
                        "Show as chart"
                    } else {
                        "Show as table"
                    },
                    false,
                    with!(me => move || {
                        me.as_table.set(!me.as_table.get());
                        me.ui.redraw();
                    }),
                ),
            ],
        )
    }

    fn over_time(&self, d: &Rc<Dashboard>, v: &Figures) -> Vec<El> {
        let s = &v.slice;
        let (range, group, metric, _) = v.choice;
        if s.totals.tokens == 0 && s.totals.cost == 0 {
            return vec![nothing()];
        }
        if self.as_table.get() {
            let rows = s.buckets.iter().rev().filter(|b| b.total > 0.0).take(60);
            return rows
                .map(|b| {
                    detailed(
                        text(f::bucket_label(b, s.unit)),
                        charts::biggest(b, &s.series, metric, d),
                        value(f::value(b.total, metric, d)),
                    )
                })
                .collect();
        }
        let chart = Bars {
            buckets: s.buckets.clone(),
            series: s.series.clone(),
            unit: s.unit,
            metric,
            dashboard: d.clone(),
        };
        let name = group.title().to_lowercase();
        vec![column(
            10.0,
            Align::Start,
            vec![
                chart.view(),
                if s.series.len() > 1 {
                    legend(&s.series)
                } else {
                    empty()
                },
                if range == Range::Today && !group.has_hours() {
                    small_note(format!(
                        "Hourly totals carry no {name}; the table below splits today by {name}."
                    ))
                } else {
                    empty()
                },
            ],
        )
        .pad_xy(0.0, 4.0)]
    }

    // Breakdown

    fn breakdown(self: &Rc<Self>, d: &Rc<Dashboard>, v: &Figures) -> Vec<El> {
        const LIMIT: usize = 10;
        let (_, group, metric, _) = v.choice;
        let all = &v.slice.rows;
        if all.is_empty() {
            return vec![nothing()];
        }
        let me = self;
        let total: f64 = all.iter().map(|r| r.agg.value(metric)).sum();
        let shown = if self.all_rows.get() {
            all.len()
        } else {
            LIMIT
        };
        let mut out: Vec<El> = all
            .iter()
            .take(shown)
            .map(|r| {
                let (id, name) = (r.id, r.name.clone());
                breakdown_row(d, r, metric, total)
                    .context(with!(me, d => move || me.row_menu(&d, group, id, &name)))
            })
            .collect();
        if all.len() > LIMIT {
            let title = if self.all_rows.get() {
                "Show Fewer".into()
            } else {
                format!("Show All {} {}s", all.len(), group.title())
            };
            let flip = with!(me => move || {
                me.all_rows.set(!me.all_rows.get());
                me.ui.redraw();
            });
            out.push(button(title, flip).link());
        }
        out
    }

    fn row_menu(
        self: &Rc<Self>,
        d: &Rc<Dashboard>,
        group: Group,
        id: usize,
        name: &str,
    ) -> Vec<MenuItem> {
        let me = self;
        let tokens = &self.tokens;
        let only = |title: String, apply: fn(&mut Filter, usize)| {
            item(
                title,
                with!(me => move || {
                    let mut f = me.filter.get();
                    apply(&mut f, id);
                    me.set_filter(f);
                }),
            )
        };
        match group {
            Group::Provider => {
                vec![only(format!("Show Only {name}"), |f, id| {
                    f.platform = Some(id)
                })]
            }
            Group::Machine => {
                vec![only(format!("Show Only {name}"), |f, id| {
                    f.machine = Some(id)
                })]
            }
            Group::Account => {
                let a = &d.accounts[id];
                let platform = a.platform.clone();
                let mut out = Vec::new();
                if a.unattributed {
                    let known = d
                        .accounts
                        .iter()
                        .filter(|c| c.platform == platform && !c.unattributed && c.known);
                    let mut items: Vec<MenuItem> = known
                        .map(|c| {
                            let account = c.id.clone();
                            item(
                                &c.label,
                                with!(tokens, platform => move || {
                                    tokens.assign(&platform, Some(&account));
                                }),
                            )
                        })
                        .collect();
                    if items.is_empty() {
                        let name = d.platform_name(&platform);
                        items.push(MenuItem::Note(format!("No saved {name} accounts")));
                    }
                    out.push(MenuItem::Sub {
                        title: "Count Towards".into(),
                        items,
                    });
                    let settings = tokens.settings();
                    let assigned = settings.as_ref().and_then(|s| s.assign.as_ref());
                    if assigned.is_some_and(|m| m.contains_key(&format!("unknown:{platform}"))) {
                        out.push(item(
                            "Keep Separate",
                            with!(tokens => move || tokens.assign(&platform, None)),
                        ));
                    }
                } else {
                    out.push(item("Rename…", with!(me, d => move || me.rename(&d, id))));
                    out.push(item(
                        "Subscription…",
                        with!(me, d => move || me.edit_plan(&d, id)),
                    ));
                }
                out.push(only("Show Only This Account".into(), |f, id| {
                    f.account = Some(id)
                }));
                out
            }
            _ => vec![],
        }
    }

    fn rename(&self, d: &Dashboard, account: usize) {
        let a = &d.accounts[account];
        (self.present)(RenameSheet::new(
            &self.tokens,
            &a.id,
            &a.label,
            self.close.clone(),
        ));
    }

    fn edit_plan(&self, d: &Dashboard, account: usize) {
        let a = &d.accounts[account];
        let current = d.subscriptions.iter().rfind(|s| s.account == account);
        if self.tokens.settings().is_none() {
            self.tokens.load_settings();
        }
        (self.present)(PlanSheet::new(&self.tokens, a, current, self.close.clone()));
    }

    // Activity

    fn activity(&self, d: &Rc<Dashboard>, v: &Figures) -> Vec<El> {
        let (range, _, metric, _) = v.choice;
        let year = Calendar {
            values: match metric {
                Metric::Tokens => v.daily_tokens.clone(),
                Metric::Cost => v.daily_cost.clone(),
            },
            tokens: v.daily_tokens.clone(),
            costs: v.daily_cost.clone(),
            dashboard: d.clone(),
            metric,
        };
        let hours = Hours {
            grid: v.slice.hour_grid,
            metric,
            dashboard: d.clone(),
        };
        let title = |s: String| text(s).font(SMALL_STRONG);
        let head = row(
            8.0,
            Align::Center,
            vec![title("Last 12 months".into()), spacer(8.0), heat_legend()],
        );
        let week = format!("By hour of the week · {}", range.title().to_lowercase());
        vec![
            column(8.0, Align::Start, vec![head, year.view()]).pad_xy(0.0, 4.0),
            column(8.0, Align::Start, vec![title(week), hours.view()]).pad_xy(0.0, 4.0),
        ]
    }

    // Subscriptions

    fn subscriptions(self: &Rc<Self>, d: &Rc<Dashboard>, v: &Figures) -> Vec<El> {
        let me = self;
        let s = &v.slice;
        let range = v.choice.0;
        let usd = |i: usize| v.by_account.get(&i).map_or(0.0, Agg::usd);
        let mut plans: BTreeMap<usize, Vec<&Subscription>> = BTreeMap::new();
        for sub in &d.subscriptions {
            plans.entry(sub.account).or_default().push(sub);
        }
        let edit = |title: &str, i: usize| {
            button(title, with!(me, d => move || me.edit_plan(&d, i))).small()
        };
        let mut out = Vec::new();

        if !plans.is_empty() {
            let paid = d.subscription_usd(s.start, s.end, None);
            let worth: f64 = plans.keys().map(|i| usd(*i)).sum();
            let ratio = (paid > 0.0 && worth > 0.0).then(|| {
                format!(
                    "usage worth {} · {}",
                    f::money(d, worth),
                    times(worth / paid)
                )
            });
            let n = d.subscriptions.len();
            out.push(detailed(
                text(format!("Plans · {}", range.title().to_lowercase())),
                format!(
                    "{n} plan{}, {} a month now",
                    plural(n),
                    f::money(d, d.monthly_usd())
                ),
                figure(
                    text(f::money_full(d, paid))
                        .font(BODY_STRONG.digits())
                        .color(SECONDARY),
                    ratio,
                ),
            ));
        }
        let mut order: Vec<usize> = plans.keys().copied().collect();
        order.sort_by(|a, b| usd(*b).total_cmp(&usd(*a)));
        for i in order {
            let paid = d.subscription_usd(s.start, s.end, Some(i));
            let worth = if paid > 0.0 {
                format!("{} its {} plan", times(usd(i) / paid), f::money(d, paid))
            } else {
                "API value".into()
            };
            let lines: Vec<String> = plans[&i].iter().map(|p| plan_line(p)).collect();
            let name = d.accounts.get(i).map_or("Account", |a| &a.label);
            out.push(detailed(
                text(name).middle(),
                lines.join(" → "),
                row(
                    10.0,
                    Align::Center,
                    vec![
                        figure(value(f::money(d, usd(i))), Some(worth)),
                        edit("Edit", i),
                    ],
                ),
            ));
        }

        let mut rest: Vec<usize> = v
            .by_account
            .keys()
            .copied()
            .filter(|i| !plans.contains_key(i))
            .filter(|i| {
                let a = d.accounts.get(*i);
                a.is_some_and(|a| !a.unattributed && !a.id.starts_with("org:"))
            })
            .collect();
        rest.sort_by(|a, b| usd(*b).total_cmp(&usd(*a)));
        if !rest.is_empty() {
            let open = self.show_unplanned.get();
            let n = rest.len();
            let title = format!("{n} account{} without a plan", plural(n));
            out.push(
                disclosure(open, text(title), &self.ui, &self.show_unplanned).pad_xy(0.0, 4.0),
            );
            if open {
                out.extend(rest.into_iter().map(|i| {
                    let worth = text(f::money(d, usd(i)))
                        .font(SMALL.digits())
                        .color(SECONDARY);
                    labeled(
                        text(&d.accounts[i].label).middle(),
                        row(10.0, Align::Center, vec![worth, edit("Add Plan…", i)]),
                    )
                    .pad(0.0, 12.0, 0.0, 0.0)
                }));
            }
        } else if plans.is_empty() {
            out.push(text("No subscriptions yet.").color(SECONDARY));
        }
        out
    }

    // Data sources

    fn data(self: &Rc<Self>, d: &Rc<Dashboard>) -> Vec<El> {
        let (me, tokens, store) = (self, &self.tokens, &self.store);
        let settings = tokens.settings();
        let mut out = vec![detailed(
            text("Track in the background"),
            background_detail(tokens),
            switch(
                "Track in the background",
                tokens.background_on(),
                with!(tokens => move |on| tokens.set_background(on)),
            ),
        )];
        out.extend(d.sources.iter().map(|s| {
            detailed(
                text(&s.name),
                source_detail(s),
                figure(
                    value(f::tokens(s.tokens)),
                    Some(format!("{} requests", f::count(s.records))),
                ),
            )
        }));
        out.extend(d.remotes.iter().map(|r| {
            let state = if !r.ok && r.too_old() {
                let name = r.name.clone();
                button(
                    "Update Dial",
                    with!(store => move || store.install_remote(&name)),
                )
                .small()
            } else {
                lowered(text(remote_state(r)).font(SMALL).color(SECONDARY), 1.0)
            };
            detailed(icon_label("server.rack", &r.name), remote_detail(r), state)
        }));
        let skipped = settings.as_ref().is_some_and(|s| s.skip_remotes);
        if !d.remotes.is_empty() || skipped {
            out.push(toggle(
                "Include servers",
                !skipped,
                with!(tokens => move |on| tokens.set_include_servers(on)),
            ));
        }
        let official = d.official.as_ref();
        out.push(self.official(
            d,
            "anthropic",
            "Anthropic API",
            official.and_then(|o| o.anthropic.as_ref()),
        ));
        out.push(self.official(
            d,
            "openai",
            "OpenAI API",
            official.and_then(|o| o.openai.as_ref()),
        ));
        for im in official.map_or(&[][..], |o| &o.imports) {
            let id = im.id.clone();
            let spent = im.totals.net_usd.or(im.totals.gross_usd).unwrap_or(0.0);
            let drop = symbol("minus.circle", 13.0)
                .color(SECONDARY)
                .on_click(with!(tokens => move || tokens.remove_import(&id)))
                .help("Remove this import")
                .label("Remove this import");
            let spent = text(f::money_full(d, spent))
                .font(SMALL.digits())
                .color(SECONDARY);
            out.push(detailed(
                icon_label("doc.text", &im.file),
                import_detail(im),
                lowered(row(8.0, Align::Center, vec![spent, drop]), 1.0),
            ));
        }
        out.push(detailed(
            text("Claude Team spend report"),
            "CSV from claude.ai › Analytics, for seats Dial can't read",
            button("Import…", with!(me => move || me.import_csv())).small(),
        ));
        out.extend(d.warnings.iter().map(|w| {
            with_icon(
                symbol("exclamationmark.triangle", 13.0).color(SECONDARY),
                text(w).color(SECONDARY),
            )
        }));
        out
    }

    fn official(
        self: &Rc<Self>,
        d: &Dashboard,
        provider: &'static str,
        title: &str,
        source: Option<&OfficialSource>,
    ) -> El {
        let (me, tokens) = (self, &self.tokens);
        let control = if source.is_some_and(|s| s.connected) {
            menu_button(
                "Connected",
                with!(tokens => move || vec![
                    item("Sync Now", with!(tokens => move || tokens.sync())),
                    item("Disconnect", with!(tokens => move || tokens.disconnect(provider))),
                ]),
            )
        } else {
            button(
                "Connect…",
                with!(me => move || {
                    (me.present)(ConnectSheet::new(&me.tokens, provider, me.close.clone()));
                }),
            )
        };
        detailed(
            text(title),
            official_detail(d, provider, source),
            control.small(),
        )
    }
}

fn nothing() -> El {
    text("No usage in this range.").color(SECONDARY)
}

/// A figure on the right of a row.
fn value(s: String) -> El {
    text(s).font(BODY.digits()).color(SECONDARY).lines(1)
}

fn icon_label(name: &str, label: &str) -> El {
    with_icon(symbol(name, 13.0), text(label).middle())
}

fn times(x: f64) -> String {
    if x >= 10.0 {
        format!("{x:.0}×")
    } else {
        format!("{x:.1}×")
    }
}

// Right now

fn live(d: &Rc<Dashboard>) -> El {
    let figure = |label: &str, tokens: i64, micros: i64, requests: i64, size: f64| {
        let cost = f::money(d, micros as f64 / 1e6);
        column(
            2.0,
            Align::Start,
            vec![
                text(label).font(SMALL).color(SECONDARY),
                text(f::tokens(tokens))
                    .font(font(size, Weight::Semibold).design(Design::Rounded))
                    .rolls(tokens),
                text(format!("{cost} · {} requests", f::count(requests)))
                    .font(SMALL.digits())
                    .color(SECONDARY),
            ],
        )
    };
    let (hour, five, today) = (&d.recent.last_hour, &d.recent.last_5h, d.today_total());
    let figures = || {
        vec![
            figure(
                "Last hour",
                hour.tokens,
                hour.cost_micros,
                hour.requests,
                28.0,
            ),
            figure(
                "Last 5 hours",
                five.tokens,
                five.cost_micros,
                five.requests,
                22.0,
            ),
            figure("Today", today.tokens, today.cost, today.requests, 22.0),
        ]
    };
    let peak = d.recent.per_minute.iter().copied().max().unwrap_or(0);
    let tick = |s: String| {
        text(s)
            .font(font(9.0, Weight::Regular))
            .color(SECONDARY)
            .lines(1)
    };
    let scale = row(
        8.0,
        Align::Center,
        vec![
            tick("60 min ago".into()),
            spacer(8.0),
            tick(format!("{} peak per minute", f::tokens(peak))),
            spacer(8.0),
            tick("Now".into()),
        ],
    );
    let minutes = d.recent.per_minute.iter().map(|v| *v as f64).collect();
    column(
        10.0,
        Align::Start,
        vec![
            Kind::Fits {
                options: vec![
                    row(28.0, Align::Start, figures()),
                    column(10.0, Align::Start, figures()),
                ],
            }
            .into(),
            column(3.0, Align::Center, vec![sparkline(minutes), scale]),
        ],
    )
    .pad_xy(0.0, 4.0)
}

// The range in figures

fn summary(d: &Dashboard, s: &Slice) -> El {
    let t = &s.totals;
    let mut top = vec![
        text(f::tokens(t.tokens))
            .font(font(44.0, Weight::Semibold))
            .tracking(-0.6),
        text("tokens").color(SECONDARY),
    ];
    let change = |now: f64, before: fn(&Agg) -> f64| {
        s.previous.as_ref().and_then(|p| f::delta(now, before(p)))
    };
    if let Some(delta) = change(t.tokens as f64, |p| p.tokens as f64) {
        let arrow = match delta.chars().next() {
            Some('+') => "arrow.up.right",
            Some('−') => "arrow.down.right",
            _ => "equal",
        };
        top.push(row(
            4.0,
            Align::Center,
            vec![
                symbol(arrow, 10.0)
                    .weight(Weight::Semibold)
                    .color(SECONDARY),
                text(format!("{delta} {}", s.range.comparison()))
                    .font(SMALL.digits())
                    .color(SECONDARY)
                    .lines(1),
            ],
        ));
    }
    let note = |on: bool, s: String| on.then_some(s);
    let per_day = if s.active_days > 0 {
        t.tokens / s.active_days as i64
    } else {
        0
    };
    let tiles = vec![
        stat(
            "At API prices",
            f::money(d, t.usd()),
            change(t.cost as f64, |p| p.cost as f64).or(note(
                s.unpriced_tokens > 0,
                format!("{} unpriced", f::tokens(s.unpriced_tokens)),
            )),
        ),
        stat(
            "Requests",
            f::count(t.requests),
            change(t.requests as f64, |p| p.requests as f64),
        ),
        stat("Sessions", f::count(s.session_count as i64), None),
        stat(
            "Served from cache",
            t.cache_hit_rate().map_or("–".into(), f::percent),
            Some("of prompt tokens".into()),
        ),
        stat(
            "Per active day",
            f::tokens(per_day),
            Some(format!(
                "{} active day{}",
                s.active_days,
                plural(s.active_days)
            )),
        ),
        stat(
            "Output",
            f::tokens(t.output),
            note(
                t.reasoning > 0,
                format!("{} reasoning", f::tokens(t.reasoning)),
            ),
        ),
    ];
    column(
        16.0,
        Align::Start,
        vec![
            row(8.0, Align::Baseline, top),
            grid(138.0, 14.0, 16.0, tiles),
        ],
    )
    .pad_xy(0.0, 6.0)
}

fn stat(label: &str, value: String, note: Option<String>) -> El {
    column(
        3.0,
        Align::Start,
        vec![
            text(label).font(SMALL).color(SECONDARY).lines(1),
            text(value).font(font(19.0, Weight::Semibold)).lines(1),
            note.map_or(empty(), |n| {
                text(n).font(SMALL.digits()).color(SECONDARY).lines(1)
            }),
        ],
    )
}

// Rows

fn swatch(c: Color) -> El {
    fill(c, 2.5).frame(9.0, 9.0)
}

fn breakdown_row(d: &Dashboard, r: &Row, metric: Metric, total: f64) -> El {
    let v = r.agg.value(metric);
    let color = series_color(r.slot);
    let share = if total > 0.0 { v / total } else { 0.0 };
    let other = match metric {
        Metric::Tokens => f::money(d, r.agg.usd()),
        Metric::Cost => format!("{} tok", f::tokens(r.agg.tokens)),
    };
    let percent = if total > 0.0 {
        f::percent(share)
    } else {
        "–".into()
    };
    let detail = r
        .detail
        .as_ref()
        .filter(|s| !s.is_empty())
        .map_or(empty(), |s| text(s).font(SMALL).color(SECONDARY).middle());
    let top = row(
        10.0,
        Align::Center,
        vec![
            swatch(color),
            column(2.0, Align::Start, vec![text(&r.name).middle(), detail]),
            spacer(8.0),
            column(
                2.0,
                Align::End,
                vec![
                    text(f::value(v, metric, d)).font(BODY.digits()),
                    text(format!("{percent} · {other}"))
                        .font(SMALL.digits())
                        .color(SECONDARY)
                        .lines(1),
                ],
            )
            .priority(1),
        ],
    );
    column(
        6.0,
        Align::Start,
        vec![
            top,
            meter(share, EMPTY, color, 5.0, 3.0).pad(0.0, 19.0, 0.0, 0.0),
        ],
    )
    .pad_xy(0.0, 2.0)
}

fn mix(s: &Slice) -> Vec<El> {
    let t = &s.totals;
    let parts = [
        ("Input", "New prompt tokens", t.input, SLOTS[4]),
        (
            "Cache writes",
            "Prompt stored for reuse",
            t.cache_write,
            SLOTS[5],
        ),
        (
            "Cache reads",
            "Prompt reused from cache",
            t.cache_read,
            SLOTS[6],
        ),
        (
            "Output",
            "Generated, including reasoning",
            t.output,
            SLOTS[7],
        ),
    ];
    let bar = split_bar(parts.iter().map(|p| (p.2 as f64, p.3)).collect());
    let mut out = vec![bar.pad_xy(0.0, 6.0)];
    out.extend(parts.map(|(name, what, n, color)| {
        let share = f::percent(n as f64 / t.tokens.max(1) as f64);
        let words = vec![text(name), text(what).font(SMALL).color(SECONDARY)];
        let label = vec![swatch(color), column(1.0, Align::Start, words)];
        labeled(
            row(8.0, Align::Center, label),
            lowered(
                row(
                    10.0,
                    Align::Center,
                    vec![
                        value(f::tokens(n)),
                        text(share)
                            .font(SMALL.digits())
                            .color(SECONDARY)
                            .min_width(34.0, Align::End),
                    ],
                ),
                1.0,
            ),
        )
    }));
    out
}

fn sessions(d: &Dashboard, s: &Slice) -> Vec<El> {
    if s.sessions.is_empty() {
        return vec![text("No sessions in this range.").color(SECONDARY)];
    }
    let show = |x: &Session| {
        let (n, cost) = (f::tokens(x.tokens), f::money(d, x.cost_micros as f64 / 1e6));
        let (big, small) = match s.metric {
            Metric::Tokens => (n, cost),
            Metric::Cost => (cost, format!("{n} tokens")),
        };
        let title = x.title.as_deref().unwrap_or_default().trim();
        let title = if title.is_empty() {
            "Untitled session"
        } else {
            title
        };
        let words = vec![
            text(title).lines(1),
            text(session_detail(d, x))
                .font(SMALL)
                .color(SECONDARY)
                .middle(),
        ];
        labeled(
            column(2.0, Align::Start, words),
            figure(value(big), Some(small)).priority(1),
        )
    };
    s.sessions.iter().take(8).map(show).collect()
}

fn session_detail(d: &Dashboard, x: &Session) -> String {
    let project = d.name(Group::Project, x.project);
    let day = f::day_short(sys::local_day(x.end));
    [
        project,
        d.name(Group::Model, x.model),
        d.name(Group::App, x.app),
        day,
    ]
    .into_iter()
    .filter(|s| s != "No project")
    .collect::<Vec<_>>()
    .join(" · ")
}

fn insights(d: &Dashboard, v: &Figures) -> Vec<El> {
    let filter = v.choice.3;
    let all = d
        .insights(filter)
        .into_iter()
        .chain(d.slice_insights(&v.slice, filter));
    all.map(|i| {
        labeled(
            with_icon(symbol(i.symbol, 13.0), text(i.title)),
            figure_in(SMALL, value(i.value), i.detail),
        )
    })
    .collect()
}

fn plan_line(s: &Subscription) -> String {
    let symbol = if s.currency == "EUR" { "€" } else { "$" };
    let price = if s.price % 1.0 == 0.0 {
        format!("{:.0}", s.price)
    } else {
        format!("{:.2}", s.price)
    };
    let detected = if s.default { " (detected)" } else { "" };
    format!("{}, {symbol}{price}/mo{detected}", s.name)
}

fn background_detail(tokens: &TokenStore) -> String {
    if !tokens.background_on() {
        return "Off: servers and APIs update only while this page is open".into();
    }
    let every = (BACKGROUND_SECS / 60.0) as i64;
    let checked = tokens.last_checked().map_or(String::new(), |at| {
        format!(" · last checked {}", sys::relative(at))
    });
    format!("About every {every} minutes at low priority, while Dial runs{checked}")
}

fn official_detail(d: &Dashboard, provider: &str, source: Option<&OfficialSource>) -> String {
    let Some(s) = source.filter(|s| s.connected) else {
        return if provider == "anthropic" {
            "Console organization usage and cost, with an Admin key"
        } else {
            "Platform organization usage and cost, with an Admin key"
        }
        .into();
    };
    if let Some(e) = s.error.as_ref().filter(|e| !e.is_empty()) {
        return e.clone();
    }
    let mut parts = Vec::new();
    parts.extend(s.org.clone().filter(|o| !o.is_empty()));
    if let (Some(a), Some(b)) = (&s.first_day, &s.last_day) {
        parts.push(format!("{a} – {b}"));
    }
    if let Some(c) = s.cost_usd.filter(|c| *c > 0.0) {
        parts.push(format!("{} billed", f::money_full(d, c)));
    }
    if let Some(at) = moment(s.synced_at.as_deref()) {
        parts.push(format!("synced {}", fmt::ago(at)));
    }
    if parts.is_empty() {
        return "Waiting for the first sync".into();
    }
    parts.join(" · ")
}

fn source_detail(s: &Source) -> String {
    let mut parts = vec![format!("{} logs", s.files)];
    if s.machine != "local" {
        parts.push(s.machine.clone());
    }
    if let (Some(a), Some(b)) = (&s.first, &s.last) {
        parts.push(format!("{a} – {b}"));
    }
    if s.kept_deleted > 0 {
        parts.push(format!("{} kept after deletion", s.kept_deleted));
    }
    if s.errors > 0 {
        parts.push(format!("{} unreadable", s.errors));
    }
    parts.join(" · ")
}

fn remote_detail(r: &Remote) -> String {
    let counted =
        (r.records > 0).then(|| format!("{} requests from {} logs", f::count(r.records), r.files));
    if r.ok {
        return counted.unwrap_or_else(|| "No usage yet".into());
    }
    let why = if r.too_old() {
        Some("needs a newer dial to update".to_string())
    } else {
        r.message.clone()
    };
    [counted, why]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn remote_state(r: &Remote) -> String {
    if r.disabled {
        return "Off".into();
    }
    match r.synced() {
        Some(at) => format!("Synced {}", fmt::ago(at)),
        None => "Not synced yet".into(),
    }
}

fn import_detail(im: &Import) -> String {
    let mut parts = Vec::new();
    if let (Some(a), Some(b)) = (im.from.as_ref().filter(|s| !s.is_empty()), &im.to) {
        parts.push(format!("{a} – {b}"));
    }
    if let (Some(i), Some(o)) = (im.totals.input, im.totals.output) {
        parts.push(format!("{} in · {} out", f::tokens(i), f::tokens(o)));
    }
    parts.join(" · ")
}
