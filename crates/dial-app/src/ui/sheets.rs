//! Sheets for accounts, servers and long-running tasks.

use super::el::*;
use super::form::*;
use super::screen::{Screen, Ui};
use super::style::*;
use crate::desk;
use crate::model::{ProfileStatus, ProviderKind};
use crate::rt;
use crate::store::{trim_reply, Edit, NewRemote, Section as Page, Store, Task};
use crate::with;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Closes the sheet it was given to.
pub type Close = Rc<dyn Fn()>;

/// Buttons at the bottom right.
pub fn buttons(left: El, right: Vec<El>) -> El {
    let mut all = vec![left, spacer(8.0)];
    all.extend(right);
    row(8.0, Align::Center, all)
}

pub fn cancel(close: &Close) -> El {
    button("Cancel", with!(close => move || close())).on_escape()
}

/// Text a sheet edits.
pub type Input = Rc<RefCell<String>>;

pub fn typed(ui: &Rc<Ui>, input: &Input) -> impl Fn(String) + 'static {
    let (ui, input) = (ui.clone(), input.clone());
    move |s| {
        *input.borrow_mut() = s;
        ui.redraw();
    }
}

/// Shows a value and redraws when it changes.
pub fn set<T: 'static>(ui: &Rc<Ui>, cell: &Rc<Cell<T>>) -> impl Fn(T) + 'static {
    let (ui, cell) = (ui.clone(), cell.clone());
    move |v| {
        cell.set(v);
        ui.redraw();
    }
}

fn trimmed(input: &Input) -> String {
    input.borrow().trim().to_string()
}

// A running task

/// Drives a long-running dial task in a sheet: live status, the sign-in link
/// or code, a field to paste a code back, and the raw output under Details.
pub struct TaskSheet {
    store: Rc<Store>,
    pub task: Rc<Task>,
    ui: Rc<Ui>,
    input: Input,
    show_log: Rc<Cell<bool>>,
    failed: Cell<bool>,
    copied: Cell<&'static str>,
}

impl TaskSheet {
    pub fn new(store: &Rc<Store>, task: Rc<Task>) -> Rc<TaskSheet> {
        Rc::new(TaskSheet {
            store: store.clone(),
            task,
            ui: Rc::default(),
            input: Rc::default(),
            show_log: Rc::default(),
            failed: Cell::default(),
            copied: Cell::default(),
        })
    }

    fn copy_button(self: &Rc<Self>, title: &'static str, tag: &'static str, what: String) -> El {
        let me = self;
        let done = self.copied.get() == tag;
        button(
            if done { "Copied" } else { title },
            with!(me => move || {
                desk::copy(&what);
                me.copied.set(tag);
                me.ui.redraw();
            }),
        )
    }

    fn submit(&self) {
        let secret = self.task.now.borrow().secret;
        let value = self.input.borrow().clone();
        if trim_reply(&value, secret).is_empty() {
            return;
        }
        self.task.send(&value);
        self.input.borrow_mut().clear();
        self.store.changed();
    }

    fn input_row(self: &Rc<Self>) -> El {
        let me = self;
        let now = self.task.now.borrow();
        let hint = now.prompt.clone().unwrap_or_else(|| {
            if now.secret {
                "Password".into()
            } else {
                "Paste the code or link from your browser".into()
            }
        });
        let empty_reply = trim_reply(&self.input.borrow(), now.secret).is_empty();
        let edit = field(
            self.input.borrow().as_str(),
            hint,
            typed(&self.ui, &self.input),
        )
        .edit_field(|f| {
            f.secret = now.secret;
            f.focus = 1;
            f.key = Rc::new(with!(me => move |k| k == FieldKey::Return && {
                me.submit();
                true
            }));
        });
        let send = button("Submit", with!(me => move || me.submit())).enabled(!empty_reply);
        let feedback = now.feedback.as_ref().map_or(empty(), small_note);
        column(
            6.0,
            Align::Start,
            vec![row(8.0, Align::Center, vec![edit, send]), feedback],
        )
    }

    fn details(&self, logs: &[String]) -> El {
        let open = self.show_log.get();
        let toggle = disclosure(
            open,
            text("Details").font(SMALL).color(SECONDARY),
            &self.ui,
            &self.show_log,
        );
        if !open {
            return toggle;
        }
        let mono = SMALL.design(Design::Mono);
        let lines = logs
            .iter()
            .map(|l| text(l).font(mono).color(SECONDARY).selectable());
        let log = column(3.0, Align::Start, lines.collect())
            .wide(Align::Start)
            .pad_all(10.0);
        let look = Look {
            fill: Some(TEXT_BACKGROUND),
            radius: 6.0,
            border: Some(Border {
                color: PRIMARY.opacity(0.1),
                width: 1.0,
            }),
            ..Look::default()
        };
        let log = scroll_to_end(logs.len(), log)
            .height(140.0)
            .panel(look, Act::default());
        column(6.0, Align::Start, vec![toggle, log])
    }
}

const ARROW: Color = rgba(0x0000_0042, 0xffff_ffff);

/// A chevron and a label that show or hide what follows.
pub fn disclosure(open: bool, label: El, ui: &Rc<Ui>, state: &Rc<Cell<bool>>) -> El {
    let name = if open {
        "chevron.down"
    } else {
        "chevron.right"
    };
    let flip = set(ui, state);
    row(
        4.0,
        Align::Center,
        vec![
            symbol(name, 9.0)
                .weight(Weight::Semibold)
                .color(ARROW)
                .frame(8.0, 12.0),
            label,
        ],
    )
    .on_click(move || flip(!open))
}

impl Screen for TaskSheet {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn can_close(&self) -> bool {
        !self.task.now.borrow().running
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let store = &self.store;
        let task = &self.task;
        let now = task.now.borrow();
        // The output explains a failure, so it opens by itself, once.
        if now.error.is_some() && !now.logs.is_empty() && !self.failed.replace(true) {
            self.show_log.set(true);
        }

        let icon = if now.running {
            spinner()
        } else if now.succeeded {
            symbol("checkmark.circle.fill", 22.0).color(GREEN)
        } else {
            symbol("xmark.circle.fill", 22.0).color(CAUTION)
        };
        let subtitle = if now.running && !task.subtitle.is_empty() {
            text(&task.subtitle).font(SMALL).color(TERTIARY)
        } else {
            empty()
        };
        let words = vec![
            text(&task.title).font(BODY_STRONG),
            text(&now.status).color(SECONDARY),
            subtitle,
        ];
        let mut parts = vec![row(
            14.0,
            Align::Start,
            vec![icon.frame(28.0, 28.0), column(3.0, Align::Start, words)],
        )];

        if let Some(err) = now
            .error
            .as_ref()
            .filter(|e| !e.is_empty() && **e != now.status)
        {
            parts.push(text(err).color(CAUTION).selectable());
        }
        if now.running {
            if let Some(code) = &now.code {
                let big = font(20.0, Weight::Semibold)
                    .design(Design::Rounded)
                    .digits();
                parts.push(
                    row(
                        12.0,
                        Align::Center,
                        vec![
                            text(code).font(big).tracking(1.5).selectable(),
                            spacer(8.0),
                            self.copy_button("Copy Code", "code", code.clone()),
                        ],
                    )
                    .notice_surface()
                    .keyed("code"),
                );
            }
            if let Some(url) = &now.url {
                let open = button(
                    "Open Sign-In Page",
                    with!(url => move || desk::open_url(&url)),
                );
                let copy = self.copy_button("Copy Link", "url", url.clone()).help(
                    "Paste it into another browser or a private window to sign in with a different account",
                );
                parts.push(row(8.0, Align::Center, vec![open.prominent(), copy]).keyed("link"));
            }
            if now.asks_code {
                parts.push(self.input_row().keyed("input"));
            }
        }
        if !now.logs.is_empty() {
            parts.push(self.details(&now.logs).keyed("details"));
        }

        let copy_log = if self.show_log.get() && !now.logs.is_empty() {
            self.copy_button("Copy Details", "log", now.logs.join("\n"))
                .link()
                .small()
        } else {
            empty()
        };
        let end = if now.running {
            let stop = with!(me, store => move || {
                me.task.cancel();
                store.dismiss_task();
            });
            button("Cancel", stop).on_escape()
        } else {
            button(
                if now.succeeded { "Done" } else { "Close" },
                with!(store => move || store.dismiss_task()),
            )
            .prominent()
            .on_return()
        };
        parts.push(buttons(copy_log, vec![end]).keyed("buttons"));
        column(18.0, Align::Start, parts)
            .pad_all(20.0)
            .width(440.0, Align::Start)
    }
}

// Adding an account

/// Asks only what a sign-in can't work out by itself.
pub struct AddAccount {
    store: Rc<Store>,
    kind: ProviderKind,
    close: Close,
    ui: Rc<Ui>,
    label: Input,
    device: Rc<Cell<bool>>,
    by_hand: Rc<Cell<bool>>,
}

impl AddAccount {
    pub fn new(store: &Rc<Store>, kind: ProviderKind, close: Close) -> Rc<AddAccount> {
        Rc::new(AddAccount {
            store: store.clone(),
            kind,
            close,
            ui: Rc::default(),
            label: Rc::default(),
            device: Rc::default(),
            by_hand: Rc::default(),
        })
    }
}

impl Screen for AddAccount {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let mut rows = vec![text_row(
            "Name",
            &self.label.borrow(),
            "Optional, defaults to the email",
            typed(&self.ui, &self.label),
        )];
        match self.kind {
            ProviderKind::Codex => rows.push(toggle(
                "Sign in with a device code",
                self.device.get(),
                set(&self.ui, &self.device),
            )),
            ProviderKind::Antigravity => rows.push(toggle(
                "Enter the code by hand",
                self.by_hand.get(),
                set(&self.ui, &self.by_hand),
            )),
            ProviderKind::Claude => {}
        }
        let height = if self.kind == ProviderKind::Claude {
            120.0
        } else {
            150.0
        };
        let note = "Your browser opens to sign in. Make sure it's signed in to the account you want to add.";
        let start = with!(me => move || {
            (me.close)();
            let (device, by_hand) = (me.device.get(), me.by_hand.get());
            me.store.add_account(me.kind, &trimmed(&me.label), device, by_hand);
        });
        column(
            0.0,
            Align::Start,
            vec![
                heading(format!("Add {} Account", self.kind.title())).pad(20.0, 20.0, 0.0, 20.0),
                form_page(vec![section(rows).note(note)], Some(height)),
                buttons(
                    empty(),
                    vec![
                        cancel(&self.close),
                        button("Continue", start).prominent().on_return(),
                    ],
                )
                .pad(0.0, 20.0, 20.0, 20.0),
            ],
        )
        .width(420.0, Align::Start)
    }
}

// Name, note and color

/// Saved together, so nothing changes until you say so.
pub struct EditLabel {
    store: Rc<Store>,
    kind: ProviderKind,
    profile: Rc<ProfileStatus>,
    close: Close,
    ui: Rc<Ui>,
    name: Input,
    note: Input,
    color: RefCell<String>,
}

impl EditLabel {
    pub fn new(
        store: &Rc<Store>,
        kind: ProviderKind,
        profile: &Rc<ProfileStatus>,
        close: Close,
    ) -> Rc<EditLabel> {
        let input = |s: &str| Rc::new(RefCell::new(s.to_string()));
        Rc::new(EditLabel {
            store: store.clone(),
            kind,
            profile: profile.clone(),
            close,
            ui: Rc::default(),
            name: input(&profile.label),
            note: input(profile.note.as_deref().unwrap_or_default()),
            color: RefCell::new(profile.color.clone().unwrap_or_default()),
        })
    }

    fn save(&self) {
        let changed =
            |new: String, old: Option<&str>| (new != old.unwrap_or_default()).then_some(new);
        let p = &self.profile;
        let edit = Edit {
            label: changed(trimmed(&self.name), Some(&p.label)),
            note: changed(trimmed(&self.note), p.note.as_deref()),
            color: changed(self.color.borrow().clone(), p.color.as_deref()),
            pin: None,
        };
        (self.close)();
        let (kind, id) = (self.kind, p.id.clone());
        self.store.go(|s| s.edit_account(kind, id, edit));
    }

    fn colors(self: &Rc<Self>) -> El {
        let me = self;
        let choice = |c: &'static str| {
            let selected = *self.color.borrow() == c;
            let mark = match tag_color(Some(c)) {
                Some(color) => dot(color, 14.0),
                None => ring(SECONDARY.opacity(0.5), 1.0, 14.0),
            };
            let around = if selected {
                ring(PRIMARY.opacity(0.85), 1.5, 20.0)
            } else {
                empty()
            };
            let name = if c.is_empty() {
                "No color".to_string()
            } else {
                c[..1].to_uppercase() + &c[1..]
            };
            layers(Align::Center, Align::Center, vec![mark, around])
                .frame(20.0, 20.0)
                .on_click(with!(me => move || {
                    *me.color.borrow_mut() = c.into();
                    me.ui.redraw();
                }))
                .help(name.clone())
                .label(name)
                .act(|a| a.selected = selected)
        };
        row(6.0, Align::Center, TAGS.map(choice).into())
    }
}

impl Screen for EditLabel {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let rows = vec![
            text_row("Name", &self.name.borrow(), "", typed(&self.ui, &self.name)),
            text_row(
                "Note",
                &self.note.borrow(),
                "Optional",
                typed(&self.ui, &self.note),
            ),
            // Half a point lower than other rows, and as much taller.
            labeled(
                text("Color"),
                self.colors().pad(1.0, 0.0, 0.0, 0.0).framed(
                    FrameSpec::default(),
                    Align::Start,
                    Align::Start,
                ),
            ),
        ];
        let save = button("Save", with!(me => move || me.save()))
            .on_return()
            .enabled(!trimmed(&self.name).is_empty());
        column(
            0.0,
            Align::Start,
            vec![
                form_page(vec![section(rows)], None),
                buttons(empty(), vec![cancel(&self.close), save]).pad(0.0, 20.0, 16.0, 20.0),
            ],
        )
        .width(420.0, Align::Start)
    }
}

// Adding a server

/// Adds a server reached over SSH.
pub struct AddServer {
    store: Rc<Store>,
    close: Close,
    ui: Rc<Ui>,
    name: Input,
    ssh: Input,
    dial_path: Input,
    follow: Rc<Cell<bool>>,
    providers: [Rc<Cell<bool>>; 3],
    saving: Cell<bool>,
}

impl AddServer {
    pub fn new(store: &Rc<Store>, close: Close) -> Rc<AddServer> {
        let on = || Rc::new(Cell::new(true));
        store.go(|s| async move { s.refresh_remotes().await });
        Rc::new(AddServer {
            store: store.clone(),
            close,
            ui: Rc::default(),
            name: Rc::default(),
            ssh: Rc::default(),
            dial_path: Rc::default(),
            follow: on(),
            providers: [on(), on(), on()],
            saving: Cell::default(),
        })
    }

    fn suggestions(self: &Rc<Self>) -> El {
        let taken: Vec<String> = self.store.status().map_or(vec![], |s| {
            s.remotes.iter().map(|r| r.name.clone()).collect()
        });
        let hosts: Vec<String> = {
            let s = self.store.state();
            let all = s.discovered.iter().map(|h| h.alias.clone());
            all.filter(|a| !taken.contains(a)).collect()
        };
        if hosts.is_empty() {
            return empty();
        }
        let me = self;
        menu_button(
            "From SSH Config",
            with!(me => move || {
                let pick = |h: &String| item(h, with!(me, h => move || {
                    *me.name.borrow_mut() = h.clone();
                    *me.ssh.borrow_mut() = h.clone();
                    me.ui.redraw();
                }));
                hosts.iter().map(pick).collect()
            }),
        )
        .small()
    }

    fn save(self: &Rc<Self>) {
        self.saving.set(true);
        self.ui.redraw();
        let chosen = ProviderKind::ALL.iter().zip(&self.providers);
        let mut providers: Vec<&'static str> = chosen
            .filter(|(_, on)| on.get())
            .map(|(k, _)| k.as_str())
            .collect();
        if providers.len() == ProviderKind::ALL.len() {
            providers.clear();
        }
        let me = self.clone();
        rt::spawn(async move {
            let name = trimmed(&me.name);
            let added = me
                .store
                .add_remote(NewRemote {
                    name: name.clone(),
                    ssh: trimmed(&me.ssh),
                    providers,
                    auto: me.follow.get(),
                    dial_path: trimmed(&me.dial_path),
                })
                .await;
            me.saving.set(false);
            me.ui.redraw();
            if added {
                me.store.set_section(Page::Server(name));
                (me.close)();
            }
        });
    }
}

impl Screen for AddServer {
    fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    fn view(self: Rc<Self>) -> El {
        let me = &self;
        let input = |label, value: &Input, hint: &str| {
            text_row(label, &value.borrow(), hint, typed(&self.ui, value))
        };
        let mut sync = vec![toggle(
            "Follow my account switches",
            self.follow.get(),
            set(&self.ui, &self.follow),
        )];
        for (k, on) in ProviderKind::ALL.iter().zip(&self.providers) {
            sync.push(toggle(k.title(), on.get(), set(&self.ui, on)));
        }
        let saving = self.saving.get();
        let ready = !saving && !trimmed(&self.name).is_empty() && !trimmed(&self.ssh).is_empty();
        let head = row(
            8.0,
            Align::Center,
            vec![heading("Add Server"), spacer(8.0), self.suggestions()],
        );
        column(
            0.0,
            Align::Start,
            vec![
                head.pad(20.0, 20.0, 0.0, 20.0),
                form_page(
                    vec![
                        section(vec![
                            input("Name", &self.name, "vps"),
                            input("SSH host", &self.ssh, "user@host"),
                        ]),
                        section(sync).titled("Sync"),
                        section(vec![input(
                            "dial on the server",
                            &self.dial_path,
                            "~/.local/bin/dial",
                        )])
                        .note("Only needed if dial lives somewhere unusual."),
                    ],
                    Some(386.0),
                ),
                buttons(
                    empty(),
                    vec![
                        cancel(&self.close),
                        button(
                            if saving { "Adding…" } else { "Add Server" },
                            with!(me => move || me.save()),
                        )
                        .prominent()
                        .on_return()
                        .enabled(ready),
                    ],
                )
                .pad(0.0, 20.0, 20.0, 20.0),
            ],
        )
        .width(440.0, Align::Start)
    }
}
