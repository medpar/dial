//! Sheets of the tokens page: a plan, a name, an Admin API key.

use super::el::*;
use super::form::*;
use super::screen::{Screen, Ui};
use super::sheets::{buttons, cancel, set, typed, Close, Input};
use super::style::*;
use crate::cal;
use crate::desk;
use crate::rt;
use crate::sys;
use crate::tokens::format as f;
use crate::tokens::{Account, Plan, PlanChange, Subscription, TokenStore};
use crate::with;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Sets the plan an account pays for, so the page can weigh it against what
/// the same tokens would cost at API prices.
pub struct PlanSheet {
    tokens: Rc<TokenStore>,
    account: String,
    label: String,
    platform: String,
    has_current: bool,
    detected: bool,
    close: Close,
    ui: Rc<Ui>,
    name: Input,
    price: Input,
    currency: RefCell<String>,
    since: Rc<Cell<i64>>,
    has_since: Rc<Cell<bool>>,
    until: Rc<Cell<i64>>,
    has_until: Rc<Cell<bool>>,
    filled: Cell<bool>,
}

impl PlanSheet {
    pub fn new(
        tokens: &Rc<TokenStore>,
        a: &Account,
        current: Option<&Subscription>,
        close: Close,
    ) -> Rc<PlanSheet> {
        let today = sys::local_day(crate::model::Stamp::now().0 as i64);
        let since = current
            .filter(|c| !c.default)
            .and_then(|c| cal::parse_day(&c.since));
        let input = |s: String| Rc::new(RefCell::new(s));
        Rc::new(PlanSheet {
            tokens: tokens.clone(),
            account: a.id.clone(),
            label: a.label.clone(),
            platform: a.platform.clone(),
            has_current: current.is_some(),
            detected: current.is_some_and(|c| c.default),
            close,
            ui: Rc::default(),
            name: input(current.map_or(String::new(), |c| c.name.clone())),
            price: input(current.map_or(String::new(), |c| f::price(c.price))),
            currency: RefCell::new(current.map_or("USD".into(), |c| c.currency.clone())),
            since: Rc::new(Cell::new(since.unwrap_or(today))),
            has_since: Rc::new(Cell::new(since.is_some())),
            until: Rc::new(Cell::new(today)),
            has_until: Rc::default(),
            filled: Cell::new(current.is_some()),
        })
    }

    /// The plans this provider sells, or all of them.
    fn presets(&self) -> Vec<Plan> {
        let catalog = self.tokens.settings().map_or(vec![], |s| s.catalog.clone());
        let prefix = match self.platform.as_str() {
            "claude" => "Claude",
            "codex" => "ChatGPT",
            "antigravity" | "gemini" => "Google",
            _ => return catalog,
        };
        let own: Vec<Plan> = catalog
            .iter()
            .filter(|p| p.name.starts_with(prefix))
            .cloned()
            .collect();
        if own.is_empty() {
            catalog
        } else {
            own
        }
    }

    fn fill(&self, p: &Plan) {
        *self.name.borrow_mut() = p.name.clone();
        *self.price.borrow_mut() = f::price(p.price);
        *self.currency.borrow_mut() = p.currency.clone();
    }

    fn parsed_price(&self) -> Option<f64> {
        let s = self.price.borrow().replace(',', ".");
        s.trim()
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite() && *v >= 0.0)
    }

    fn finish(&self, change: PlanChange) {
        (self.close)();
        self.tokens.change_plan(&self.account, change);
    }

    fn save(&self) {
        let Some(price) = self.parsed_price() else {
            return;
        };
        let day = |on: &Cell<bool>, day: &Cell<i64>| on.get().then(|| cal::day_string(day.get()));
        self.finish(PlanChange::Save {
            name: self.name.borrow().trim().to_string(),
            price,
            currency: self.currency.borrow().clone(),
            since: day(&self.has_since, &self.since),
            until: day(&self.has_until, &self.until),
        });
    }

    fn rows(self: &Rc<Self>, presets: Vec<Plan>) -> Vec<El> {
        let me = self;
        let ui = &self.ui;
        let mut choices = vec![
            (Some(String::new()), "Custom".to_string()),
            (None, String::new()),
        ];
        choices.extend(presets.iter().map(|p| {
            let symbol = if p.currency == "EUR" { "€" } else { "$" };
            let title = format!("{} · {symbol}{}", p.name, f::price(p.price));
            (Some(p.name.clone()), title)
        }));
        let name = self.name.borrow().clone();
        let current = presets
            .iter()
            .find(|p| p.name == name)
            .map_or(String::new(), |p| p.name.clone());
        let plan = picker_row(
            "Plan",
            choices,
            &Some(current),
            true,
            with!(me => move |picked: Option<String>| {
                if let Some(p) = presets.iter().find(|p| Some(&p.name) == picked.as_ref()) {
                    me.fill(p);
                    me.ui.redraw();
                }
            }),
        );
        let price = field(self.price.borrow().as_str(), "100", typed(ui, &self.price))
            .edit_field(|f| f.look = FieldLook::Row);
        let currencies = ["USD", "EUR"].map(|c| (c.to_string(), c.to_string()));
        let currency = picker(
            "Currency",
            currencies.into(),
            &self.currency.borrow().clone(),
            with!(me => move |c: String| {
                *me.currency.borrow_mut() = c;
                me.ui.redraw();
            }),
        );
        let mut rows = vec![
            plan,
            text_row("Name", &name, "Claude Max 5x", typed(ui, &self.name)),
            labeled(
                text("Price per month"),
                row(8.0, Align::Center, vec![price, currency]).priority(-1),
            ),
            toggle(
                "Started on a known date",
                self.has_since.get(),
                set(ui, &self.has_since),
            ),
        ];
        if self.has_since.get() {
            let pick = day_picker("Since", self.since.get(), None, set(ui, &self.since));
            rows.push(labeled(text("Since"), pick));
        }
        rows.push(toggle(
            "Ended",
            self.has_until.get(),
            set(ui, &self.has_until),
        ));
        if self.has_until.get() {
            let min = self.has_since.get().then(|| self.since.get());
            self.until
                .set(self.until.get().max(min.unwrap_or(i64::MIN)));
            let pick = day_picker("Until", self.until.get(), min, set(ui, &self.until));
            rows.push(labeled(text("Until"), pick));
        }
        rows
    }
}

impl Screen for PlanSheet {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let presets = self.presets();
        // The catalog may still be on its way when the sheet opens.
        if let Some(first) = presets.first().filter(|_| !self.filled.get()) {
            self.filled.set(true);
            self.fill(first);
        }
        let more = with!(me => move || {
            let mut out = vec![item("No Subscription", with!(me => move || me.finish(PlanChange::NoPlan)))];
            if !me.has_current || !me.detected {
                out.push(item("Use Detected Plan", with!(me => move || me.finish(PlanChange::Detected))));
            }
            out
        });
        let valid = !self.name.borrow().trim().is_empty() && self.parsed_price().is_some();
        let save = button("Save", with!(me => move || me.save()))
            .prominent()
            .on_return()
            .enabled(valid);
        let days = [&self.has_since, &self.has_until].map(|c| f64::from(u8::from(c.get())));
        let height = 230.0 + 38.0 * days.iter().sum::<f64>();
        let head = vec![heading("Subscription"), text(&self.label).color(SECONDARY)];
        column(
            16.0,
            Align::Start,
            vec![
                column(3.0, Align::Start, head),
                form_of_height(vec![section(self.rows(presets))], height),
                small_note("A plan without a start date counts from your first use of the account. Saving a plan with a start date after the current one keeps both, so price changes stay in the history."),
                buttons(menu_button("More", more), vec![cancel(&self.close), save]),
            ],
        )
        .pad_all(20.0)
        .width(440.0, Align::Start)
    }
}

/// A name for the tokens page only.
pub struct RenameSheet {
    tokens: Rc<TokenStore>,
    account: String,
    current: String,
    close: Close,
    ui: Rc<Ui>,
    name: Input,
}

impl RenameSheet {
    pub fn new(
        tokens: &Rc<TokenStore>,
        account: &str,
        current: &str,
        close: Close,
    ) -> Rc<RenameSheet> {
        Rc::new(RenameSheet {
            tokens: tokens.clone(),
            account: account.into(),
            current: current.into(),
            close,
            ui: Rc::default(),
            name: Rc::new(RefCell::new(current.into())),
        })
    }

    fn save(&self) {
        (self.close)();
        self.tokens.set_label(&self.account, &self.name.borrow());
    }
}

impl Screen for RenameSheet {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let edit = field(
            self.name.borrow().as_str(),
            self.current.as_str(),
            typed(&self.ui, &self.name),
        )
        .edit_field(|f| f.focus = 1);
        let save = button("Save", with!(me => move || me.save()))
            .prominent()
            .on_return();
        column(
            16.0,
            Align::Start,
            vec![
                heading("Rename Account"),
                edit,
                small_note(
                    "The name shows in the dashboard only. Leave it empty to go back to the email.",
                ),
                buttons(empty(), vec![cancel(&self.close), save]),
            ],
        )
        .pad_all(20.0)
        .width(380.0, Align::Start)
    }
}

/// Stores an organization Admin API key in the Keychain and downloads the
/// organization's whole usage and cost history.
pub struct ConnectSheet {
    tokens: Rc<TokenStore>,
    provider: &'static str,
    close: Close,
    ui: Rc<Ui>,
    key: Input,
    working: Cell<bool>,
}

struct Words {
    title: &'static str,
    what: &'static str,
    prefix: &'static str,
    page: &'static str,
    host: &'static str,
}

const ANTHROPIC: Words = Words {
    title: "Connect Anthropic API",
    what: "Adds every model call your Console organization made through the API, with what it was billed, back to its first day.",
    prefix: "sk-ant-admin",
    page: "https://console.anthropic.com/settings/admin-keys",
    host: "api.anthropic.com",
};
const OPENAI: Words = Words {
    title: "Connect OpenAI API",
    what: "Adds every completion your Platform organization made through the API, with what it was billed, back to its first day.",
    prefix: "sk-admin",
    page: "https://platform.openai.com/settings/organization/admin-keys",
    host: "api.openai.com",
};

impl ConnectSheet {
    pub fn new(tokens: &Rc<TokenStore>, provider: &'static str, close: Close) -> Rc<ConnectSheet> {
        Rc::new(ConnectSheet {
            tokens: tokens.clone(),
            provider,
            close,
            ui: Rc::default(),
            key: Rc::default(),
            working: Cell::default(),
        })
    }

    fn connect(self: &Rc<Self>) {
        let key = self.key.borrow().trim().to_string();
        if key.is_empty() || self.working.replace(true) {
            return;
        }
        self.ui.redraw();
        let me = self.clone();
        rt::spawn(async move {
            let ok = me.tokens.connect(me.provider, &key).await;
            me.working.set(false);
            if ok {
                me.key.borrow_mut().clear();
                (me.close)();
            }
            me.ui.redraw();
        });
    }
}

impl Screen for ConnectSheet {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let w = if self.provider == "anthropic" {
            &ANTHROPIC
        } else {
            &OPENAI
        };
        let working = self.working.get();
        let key = self.key.borrow().trim().to_string();
        let edit = field(
            self.key.borrow().as_str(),
            format!("{}…", w.prefix),
            typed(&self.ui, &self.key),
        )
        .enabled(!working)
        .edit_field(|f| {
            f.secret = true;
            f.focus = 1;
        });
        let warning = if key.is_empty() || key.starts_with(w.prefix) {
            empty()
        } else {
            row(
                6.0,
                Align::FirstLine,
                vec![
                    symbol("exclamationmark.triangle", 11.0).color(SECONDARY),
                    small_note("This doesn't look like an Admin key. Regular API keys can't read usage reports."),
                ],
            )
        };
        let page = w.page;
        let progress = if working {
            row(
                8.0,
                Align::Center,
                vec![spinner(), small_note("Downloading usage history…")],
            )
        } else {
            empty()
        };
        let connect = button("Connect", with!(me => move || me.connect()))
            .prominent()
            .on_return()
            .enabled(!key.is_empty() && !working);
        column(
            16.0,
            Align::Start,
            vec![
                column(
                    3.0,
                    Align::Start,
                    vec![heading(w.title), text(w.what).color(SECONDARY)],
                ),
                edit.keyed("key"),
                warning,
                row(
                    4.0,
                    Align::Center,
                    vec![
                        small_note("Only an organization admin can create one."),
                        button("Open Admin Keys", move || desk::open_url(page)).link().small(),
                    ],
                ),
                small_note(format!("The key stays in your Keychain and is only sent to {}. Usage on personal Claude, ChatGPT or Gemini plans isn't part of these reports.", w.host)),
                buttons(progress, vec![cancel(&self.close).enabled(!working), connect]),
            ],
        )
        .pad_all(20.0)
        .width(460.0, Align::Start)
    }
}
