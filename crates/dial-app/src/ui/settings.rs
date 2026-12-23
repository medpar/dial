//! The settings window's three panes.

use super::el::*;
use super::form::*;
use super::screen::{Screen, Ui};
use super::style::*;
use crate::desk;
use crate::fmt::plural;
use crate::store::{BarReadout, Store};
use crate::terminal;
use crate::with;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pane {
    General,
    Switching,
    Maintenance,
}

impl Pane {
    pub const ALL: [Pane; 3] = [Pane::General, Pane::Switching, Pane::Maintenance];

    pub fn title(self) -> &'static str {
        match self {
            Pane::General => "General",
            Pane::Switching => "Switching",
            Pane::Maintenance => "Maintenance",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Pane::General => "gearshape",
            Pane::Switching => "arrow.left.arrow.right",
            Pane::Maintenance => "clock.arrow.circlepath",
        }
    }

    pub fn size(self) -> Size {
        size(
            460.0,
            match self {
                Pane::General => 268.0,
                Pane::Switching => 300.0,
                Pane::Maintenance => 380.0,
            },
        )
    }
}

pub struct Settings {
    store: Rc<Store>,
    pub pane: Pane,
    ui: Rc<Ui>,
}

fn named<T>(choices: impl IntoIterator<Item = (T, &'static str)>) -> Vec<(T, String)> {
    choices.into_iter().map(|(v, s)| (v, s.into())).collect()
}

impl Settings {
    pub fn new(store: &Rc<Store>, pane: Pane) -> Rc<Settings> {
        Rc::new(Settings {
            store: store.clone(),
            pane,
            ui: Rc::default(),
        })
    }

    fn setting(&self, label: &str, key: &'static str, on: bool) -> El {
        let store = &self.store;
        toggle(
            label,
            on,
            with!(store => move |v| store.set_config(key, v.to_string())),
        )
    }

    fn general(&self) -> Vec<Section> {
        let store = &self.store;
        let ui = &self.ui;
        let bar = store.bar_readout();
        let raw = BarReadout::ALL
            .iter()
            .find(|r| r.0 == bar)
            .map_or("none", |r| r.1);
        let terminal = store
            .config()
            .preferred_terminal
            .unwrap_or_else(|| "Terminal".into());
        vec![
            section(vec![
                toggle(
                    "Open Dial at login",
                    desk::opens_at_login(),
                    with!(ui => move |on| {
                        desk::open_at_login(on);
                        ui.redraw();
                    }),
                ),
                labeled(
                    text("Show the popover"),
                    text("⌥⌘D").font(BODY.digits()).color(SECONDARY),
                ),
            ]),
            section(vec![
                picker_row(
                    "Menu bar shows",
                    named(BarReadout::ALL.map(|r| (r.1, r.2))),
                    &raw,
                    true,
                    with!(store => move |v| store.set_bar_readout(v)),
                ),
                picker_row(
                    "Terminal",
                    named(terminal::APPS.iter().map(|a| (a.id.to_string(), a.name))),
                    &terminal,
                    true,
                    with!(store => move |v| store.set_config("preferred_terminal", v)),
                ),
            ]),
        ]
    }

    fn switching(&self) -> Vec<Section> {
        let store = &self.store;
        let cfg = store.config();
        let click = cfg
            .claude_click_action
            .unwrap_or_else(|| "cli_and_focus".into());
        vec![
            section(vec![
                picker_row(
                    "Clicking a Claude account",
                    named([
                        ("cli_and_focus".to_string(), "Shows its window if open"),
                        ("cli_and_show".to_string(), "Opens its window"),
                        ("cli_only".to_string(), "Switches Claude Code only"),
                    ]),
                    &click,
                    true,
                    with!(store => move |v| store.set_config("claude_click_action", v)),
                ),
                self.setting(
                    "Restart Codex after switching",
                    "restart_apps",
                    cfg.restart_apps,
                ),
            ]),
            section(vec![self.setting(
                "Reload Antigravity after switching",
                "auto_reload_antigravity",
                cfg.auto_reload_antigravity,
            )])
            .note("When off, Dial asks first so a running conversation isn't cut short."),
            section(vec![self.setting(
                "Save logins made outside Dial",
                "auto_import_external",
                cfg.auto_import_external,
            )]),
        ]
    }

    fn maintenance(&self) -> Vec<Section> {
        let store = &self.store;
        let cfg = store.config();
        let hours = [1i64, 2, 3, 6, 12].map(|n| (n, format!("{n} hour{}", plural(n as usize))));
        let mut days = vec![(0i64, "Never".to_string())];
        days.extend([3i64, 5, 7, 14, 30].map(|n| (n, format!("After {n} days"))));
        vec![
            section(vec![
                picker_row(
                    "Update usage every",
                    [2i64, 5, 10, 15, 30]
                        .map(|n| (n, format!("{n} minutes")))
                        .into(),
                    &store.refresh_minutes(),
                    true,
                    with!(store => move |n| store.set_refresh_minutes(n)),
                ),
                self.setting(
                    "Keep unused logins signed in",
                    "refresh_inactive",
                    cfg.refresh_inactive,
                ),
                picker_row(
                    "Check logins every",
                    hours.into(),
                    &cfg.keepalive_hours,
                    cfg.refresh_inactive,
                    with!(store => move |n| store.set_config("keepalive_hours", n.to_string())),
                ),
            ]),
            section(vec![picker_row(
                "Remove expired accounts",
                days,
                &cfg.prune_expired_days,
                true,
                with!(store => move |n| store.set_config("prune_expired_days", n.to_string())),
            )])
            .note("Only logins that stay expired are removed. The account in use never is."),
            section(vec![
                labeled(
                    text("Data folder"),
                    button("Show in Finder", || {
                        desk::reveal(&format!("{}/.dial", crate::client::home()));
                    }),
                ),
                labeled(
                    text("Version"),
                    text(store.status().map_or("–".into(), |s| s.version.clone()))
                        .font(BODY.digits())
                        .color(SECONDARY),
                ),
            ]),
        ]
    }
}

impl Screen for Settings {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        form(match self.pane {
            Pane::General => self.general(),
            Pane::Switching => self.switching(),
            Pane::Maintenance => self.maintenance(),
        })
    }
}
