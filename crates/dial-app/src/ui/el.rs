//! What a screen is made of. A screen is a function from state to a tree of
//! `El`; the layout works like SwiftUI's: a parent proposes a size, the child
//! picks its own, the parent places it.

use super::style::*;
use std::cell::RefCell;
use std::rc::Rc;

pub type Action = Rc<dyn Fn()>;
pub type MenuFn = Rc<dyn Fn() -> Vec<MenuItem>>;
/// What to show next to the pointer in something of this size, and where.
pub type TipFn = Rc<dyn Fn(Size, Point) -> Option<(Point, El)>>;
/// Sizes already worked out, with the width and height offered for them.
type Sizes = RefCell<Vec<(Option<f64>, Option<f64>, Size)>>;

#[derive(Clone)]
pub enum MenuItem {
    Item {
        title: String,
        checked: bool,
        enabled: bool,
        action: Action,
    },
    Sub {
        title: String,
        items: Vec<MenuItem>,
    },
    Note(String),
    Separator,
}

pub fn item(title: impl Into<String>, action: impl Fn() + 'static) -> MenuItem {
    MenuItem::Item {
        title: title.into(),
        checked: false,
        enabled: true,
        action: Rc::new(action),
    }
}

impl MenuItem {
    pub fn checked(self, on: bool) -> MenuItem {
        match self {
            MenuItem::Item {
                title,
                enabled,
                action,
                ..
            } => MenuItem::Item {
                title,
                checked: on,
                enabled,
                action,
            },
            other => other,
        }
    }

    pub fn enabled(self, on: bool) -> MenuItem {
        match self {
            MenuItem::Item {
                title,
                checked,
                action,
                ..
            } => MenuItem::Item {
                title,
                checked,
                enabled: on,
                action,
            },
            other => other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Axis {
    Row,
    Column,
}

/// Across a stack, or on either axis of a frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Start,
    Center,
    End,
    /// In a row: the middles of everyone's first lines meet.
    FirstLine,
    /// The same, but the first child decides where the line is: whatever is
    /// taller sticks out at the top.
    LeadingLine,
    /// In a row: first baselines meet.
    Baseline,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Insets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[derive(Clone, Copy, Default)]
pub struct FrameSpec {
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub min_w: Option<f64>,
    pub max_w: Option<f64>,
    pub min_h: Option<f64>,
    pub max_h: Option<f64>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Span {
    pub text: String,
    pub font: Font,
    pub color: Color,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Truncate {
    Tail,
    Middle,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Text {
    pub spans: Vec<Span>,
    pub lines: Option<usize>,
    pub truncate: Truncate,
    pub align: Align,
    pub selectable: bool,
    pub tracking: f64,
    /// New words blend in.
    pub soft: bool,
    /// The number it shows: another one rolls in, up or down.
    pub rolls: Option<i64>,
}

impl Text {
    pub fn font(&self) -> Font {
        self.spans.first().map_or(BODY, |s| s.font)
    }

    pub fn string(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Symbol {
    pub name: String,
    pub size: f64,
    pub weight: Weight,
    pub color: Color,
    /// Turns, to say something is being refreshed.
    pub spin: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shadow {
    pub color: Color,
    pub radius: f64,
    pub y: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Border {
    pub color: Color,
    pub width: f64,
}

/// How a box is painted. The default paints nothing.
#[derive(Clone, PartialEq, Debug)]
pub struct Look {
    pub fill: Option<Color>,
    pub radius: f64,
    pub border: Option<Border>,
    pub shadow: Option<Shadow>,
    pub opacity: f64,
    /// Blurred background, for things that float.
    pub material: bool,
    /// Moves to a new size instead of jumping there.
    pub glide: bool,
    /// Fades in when it appears.
    pub fade: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            fill: None,
            radius: 0.0,
            border: None,
            shadow: None,
            opacity: 1.0,
            material: false,
            glide: false,
            fade: false,
        }
    }
}

#[derive(Clone, Default)]
pub struct Act {
    pub click: Option<Action>,
    /// A menu that opens on click.
    pub drop: Option<MenuFn>,
    /// A menu for the right mouse button.
    pub context: Option<MenuFn>,
    pub hover: Option<Rc<dyn Fn(bool)>>,
    pub help: Option<String>,
    /// Read by VoiceOver.
    pub label: Option<String>,
    pub selected: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ButtonLook {
    Plain,
    Prominent,
    Link,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shortcut {
    None,
    Return,
    Escape,
}

#[derive(Clone)]
pub struct Button {
    pub title: String,
    pub symbol: Option<&'static str>,
    pub look: ButtonLook,
    pub small: bool,
    /// Above a box of a form, where older systems make it bold.
    pub heading: bool,
    pub enabled: bool,
    pub tint: Option<Color>,
    pub shortcut: Shortcut,
    pub action: Action,
    /// A menu instead of an action.
    pub menu: Option<MenuFn>,
}

#[derive(Clone)]
pub struct Popup {
    /// Titles; `None` is a separator.
    pub items: Vec<Option<String>>,
    pub selected: Option<usize>,
    pub small: bool,
    pub enabled: bool,
    /// Quiet until pointed at, as in settings rows.
    pub quiet: bool,
    pub label: &'static str,
    pub pick: Rc<dyn Fn(usize)>,
}

#[derive(Clone)]
pub struct Segments {
    pub items: Vec<&'static str>,
    pub selected: usize,
    pub small: bool,
    pub label: &'static str,
    pub pick: Rc<dyn Fn(usize)>,
}

#[derive(Clone)]
pub struct Switch {
    pub on: bool,
    pub label: String,
    pub flip: Rc<dyn Fn(bool)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FieldLook {
    Rounded,
    /// Borderless and right-aligned, as in settings rows.
    Row,
    Search,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FieldKey {
    Up,
    Down,
    Return,
    Escape,
}

#[derive(Clone)]
pub struct Field {
    pub text: String,
    pub placeholder: String,
    pub look: FieldLook,
    pub secret: bool,
    pub enabled: bool,
    /// Moves the cursor here whenever this number changes.
    pub focus: u64,
    pub change: Rc<dyn Fn(String)>,
    /// Says whether it used the key.
    pub key: Rc<dyn Fn(FieldKey) -> bool>,
}

#[derive(Clone)]
pub struct DayPicker {
    /// Days since 1970.
    pub day: i64,
    pub min: Option<i64>,
    pub label: &'static str,
    pub change: Rc<dyn Fn(i64)>,
}

/// Something drawn by hand. The pointer only redraws the canvas itself.
#[derive(Clone)]
pub struct Canvas {
    pub draw: Rc<dyn Fn(Size, Option<Point>) -> Vec<Op>>,
    pub tip: Option<TipFn>,
    pub height: Rc<dyn Fn(f64) -> f64>,
    pub label: String,
}

pub enum Kind {
    Empty,
    Stack {
        axis: Axis,
        spacing: f64,
        align: Align,
        children: Vec<El>,
    },
    Layers {
        x: Align,
        y: Align,
        children: Vec<El>,
    },
    /// Fills lines left to right.
    Flow {
        spacing: f64,
        line_spacing: f64,
        children: Vec<El>,
    },
    /// As many equal columns as fit.
    Grid {
        min: f64,
        spacing: f64,
        line_spacing: f64,
        children: Vec<El>,
    },
    /// The first that fits the width.
    Fits {
        options: Vec<El>,
    },
    Spacer {
        min: f64,
    },
    /// Takes all the space it is offered.
    Greedy,
    Pad {
        insets: Insets,
        child: Box<El>,
    },
    Frame {
        spec: FrameSpec,
        x: Align,
        y: Align,
        child: Box<El>,
    },
    /// Keeps its natural width.
    Natural {
        child: Box<El>,
    },
    /// As wide as a share of what it is offered.
    Share {
        fraction: f64,
        min: f64,
        child: Box<El>,
    },
    Panel {
        look: Look,
        act: Act,
        child: Box<El>,
    },
    Scroll {
        /// Bring the child with this key into view when it changes.
        show: Option<String>,
        /// Stay at the end while this grows.
        end: Option<usize>,
        child: Box<El>,
    },
    Text(Text),
    Symbol(Symbol),
    Spinner {
        small: bool,
    },
    Button(Button),
    Popup(Popup),
    Segments(Segments),
    Switch(Switch),
    Field(Field),
    DayPicker(DayPicker),
    Canvas(Canvas),
}

pub struct El {
    pub kind: Kind,
    pub key: Option<String>,
    /// Gets its space before siblings with less.
    pub priority: i32,
    pub(super) sizes: Sizes,
}

impl From<Kind> for El {
    fn from(kind: Kind) -> El {
        El {
            kind,
            key: None,
            priority: 0,
            sizes: RefCell::default(),
        }
    }
}

// Containers

pub fn column(spacing: f64, align: Align, children: Vec<El>) -> El {
    Kind::Stack {
        axis: Axis::Column,
        spacing,
        align,
        children,
    }
    .into()
}

pub fn row(spacing: f64, align: Align, children: Vec<El>) -> El {
    Kind::Stack {
        axis: Axis::Row,
        spacing,
        align,
        children,
    }
    .into()
}

pub fn layers(x: Align, y: Align, children: Vec<El>) -> El {
    Kind::Layers { x, y, children }.into()
}

pub fn flow(spacing: f64, line_spacing: f64, children: Vec<El>) -> El {
    Kind::Flow {
        spacing,
        line_spacing,
        children,
    }
    .into()
}

pub fn grid(min: f64, spacing: f64, line_spacing: f64, children: Vec<El>) -> El {
    Kind::Grid {
        min,
        spacing,
        line_spacing,
        children,
    }
    .into()
}

pub fn scroll(child: El) -> El {
    Kind::Scroll {
        show: None,
        end: None,
        child: Box::new(child),
    }
    .into()
}

pub fn scroll_showing(key: Option<String>, child: El) -> El {
    Kind::Scroll {
        show: key,
        end: None,
        child: Box::new(child),
    }
    .into()
}

pub fn scroll_to_end(length: usize, child: El) -> El {
    Kind::Scroll {
        show: None,
        end: Some(length),
        child: Box::new(child),
    }
    .into()
}

pub fn spacer(min: f64) -> El {
    Kind::Spacer { min }.into()
}

pub fn empty() -> El {
    Kind::Empty.into()
}

/// A painted rectangle that fills its frame.
pub fn fill(color: Color, radius: f64) -> El {
    El::from(Kind::Greedy).panel(
        Look {
            fill: Some(color),
            radius,
            ..Look::default()
        },
        Act::default(),
    )
}

pub fn dot(color: Color, size: f64) -> El {
    fill(color, size / 2.0).frame(size, size)
}

pub fn ring(color: Color, width: f64, size: f64) -> El {
    let look = Look {
        radius: size / 2.0,
        border: Some(Border { color, width }),
        ..Look::default()
    };
    El::from(Kind::Greedy)
        .panel(look, Act::default())
        .frame(size, size)
}

/// A track with the first `fraction` of it filled.
pub fn meter(fraction: f64, track: Color, color: Color, height: f64, min: f64) -> El {
    let fraction = fraction.clamp(0.0, 1.0);
    let look = Look {
        fill: Some(color),
        radius: height / 2.0,
        glide: true,
        ..Look::default()
    };
    let bar = El::from(Kind::Greedy).panel(look, Act::default());
    let bar = Kind::Share {
        fraction,
        min: if fraction > 0.0 { min } else { 0.0 },
        child: Box::new(bar),
    };
    layers(
        Align::Start,
        Align::Center,
        vec![fill(track, height / 2.0), bar.into()],
    )
    .height(height)
}

pub fn hairline(color: Color) -> El {
    fill(color, 0.0).height(1.0)
}

// Leaves

pub fn text(s: impl Into<String>) -> El {
    spans(vec![Span {
        text: s.into(),
        font: BODY,
        color: PRIMARY,
    }])
}

pub fn spans(spans: Vec<Span>) -> El {
    Kind::Text(Text {
        spans,
        lines: None,
        truncate: Truncate::Tail,
        align: Align::Start,
        selectable: false,
        tracking: 0.0,
        soft: false,
        rolls: None,
    })
    .into()
}

pub fn symbol(name: impl Into<String>, size: f64) -> El {
    Kind::Symbol(Symbol {
        name: name.into(),
        size,
        weight: Weight::Regular,
        color: PRIMARY,
        spin: false,
    })
    .into()
}

pub fn spinner() -> El {
    Kind::Spinner { small: false }.into()
}

pub fn mini_spinner() -> El {
    Kind::Spinner { small: true }.into()
}

pub fn button(title: impl Into<String>, action: impl Fn() + 'static) -> El {
    Kind::Button(Button {
        title: title.into(),
        symbol: None,
        look: ButtonLook::Plain,
        small: false,
        heading: false,
        enabled: true,
        tint: None,
        shortcut: Shortcut::None,
        action: Rc::new(action),
        menu: None,
    })
    .into()
}

pub fn menu_button(title: impl Into<String>, menu: impl Fn() -> Vec<MenuItem> + 'static) -> El {
    let mut b = button(title, || {});
    b.edit_button(|b| b.menu = Some(Rc::new(menu)));
    b
}

pub fn field(
    text: impl Into<String>,
    placeholder: impl Into<String>,
    change: impl Fn(String) + 'static,
) -> El {
    Kind::Field(Field {
        text: text.into(),
        placeholder: placeholder.into(),
        look: FieldLook::Rounded,
        secret: false,
        enabled: true,
        focus: 0,
        change: Rc::new(change),
        key: Rc::new(|_| false),
    })
    .into()
}

pub fn switch(label: impl Into<String>, on: bool, flip: impl Fn(bool) + 'static) -> El {
    Kind::Switch(Switch {
        on,
        label: label.into(),
        flip: Rc::new(flip),
    })
    .into()
}

pub fn popup(
    label: &'static str,
    items: Vec<Option<String>>,
    selected: Option<usize>,
    pick: impl Fn(usize) + 'static,
) -> El {
    Kind::Popup(Popup {
        items,
        selected,
        small: false,
        enabled: true,
        quiet: false,
        label,
        pick: Rc::new(pick),
    })
    .into()
}

pub fn segments(
    label: &'static str,
    items: Vec<&'static str>,
    selected: usize,
    pick: impl Fn(usize) + 'static,
) -> El {
    Kind::Segments(Segments {
        items,
        selected,
        small: false,
        label,
        pick: Rc::new(pick),
    })
    .into()
}

pub fn day_picker(
    label: &'static str,
    day: i64,
    min: Option<i64>,
    change: impl Fn(i64) + 'static,
) -> El {
    Kind::DayPicker(DayPicker {
        day,
        min,
        label,
        change: Rc::new(change),
    })
    .into()
}

pub fn canvas(
    label: impl Into<String>,
    height: f64,
    draw: impl Fn(Size, Option<Point>) -> Vec<Op> + 'static,
) -> El {
    Kind::Canvas(Canvas {
        draw: Rc::new(draw),
        tip: None,
        height: Rc::new(move |_| height),
        label: label.into(),
    })
    .into()
}

// Modifiers

impl El {
    /// Calls `f` with everything in here.
    pub fn each(&mut self, f: &mut dyn FnMut(&mut Kind)) {
        f(&mut self.kind);
        match &mut self.kind {
            Kind::Stack { children, .. }
            | Kind::Layers { children, .. }
            | Kind::Flow { children, .. }
            | Kind::Grid { children, .. }
            | Kind::Fits { options: children } => children.iter_mut().for_each(|c| c.each(f)),
            Kind::Pad { child, .. }
            | Kind::Frame { child, .. }
            | Kind::Natural { child }
            | Kind::Share { child, .. }
            | Kind::Panel { child, .. }
            | Kind::Scroll { child, .. } => child.each(f),
            _ => {}
        }
    }

    /// The most room this was offered when it came out `w` wide.
    pub fn room(&self, w: f64) -> f64 {
        let sizes = self.sizes.borrow();
        let same = sizes.iter().filter(|s| s.2.w == w);
        same.filter_map(|s| s.0).fold(w, f64::max)
    }

    pub fn keyed(mut self, key: impl Into<String>) -> El {
        self.key = Some(key.into());
        self
    }

    pub fn priority(mut self, p: i32) -> El {
        self.priority = p;
        self
    }

    fn edit_text(mut self, f: impl FnOnce(&mut Text)) -> El {
        if let Kind::Text(t) = &mut self.kind {
            f(t);
        }
        self
    }

    fn edit_symbol(mut self, f: impl FnOnce(&mut Symbol)) -> El {
        if let Kind::Symbol(s) = &mut self.kind {
            f(s);
        }
        self
    }

    pub(super) fn edit_button(&mut self, f: impl FnOnce(&mut Button)) {
        if let Kind::Button(b) = &mut self.kind {
            f(b);
        }
    }

    fn with_button(mut self, f: impl FnOnce(&mut Button)) -> El {
        self.edit_button(f);
        self
    }

    pub fn edit_field(mut self, f: impl FnOnce(&mut Field)) -> El {
        if let Kind::Field(x) = &mut self.kind {
            f(x);
        }
        self
    }

    pub fn font(self, font: Font) -> El {
        self.edit_text(|t| t.spans.iter_mut().for_each(|s| s.font = font))
    }

    pub fn color(self, color: Color) -> El {
        self.edit_text(|t| t.spans.iter_mut().for_each(|s| s.color = color))
            .edit_symbol(|s| s.color = color)
    }

    pub fn weight(self, weight: Weight) -> El {
        self.edit_text(|t| t.spans.iter_mut().for_each(|s| s.font.weight = weight))
            .edit_symbol(|s| s.weight = weight)
    }

    pub fn spin(self, on: bool) -> El {
        self.edit_symbol(|s| s.spin = on)
    }

    pub fn lines(self, n: usize) -> El {
        self.edit_text(|t| t.lines = Some(n))
    }

    /// One line, shortened in the middle: for names and paths.
    pub fn middle(self) -> El {
        self.edit_text(|t| {
            t.lines = Some(1);
            t.truncate = Truncate::Middle;
        })
    }

    pub fn text_align(self, align: Align) -> El {
        self.edit_text(|t| t.align = align)
    }

    pub fn selectable(self) -> El {
        self.edit_text(|t| t.selectable = true)
    }

    pub fn soft(self) -> El {
        self.edit_text(|t| t.soft = true)
    }

    pub fn rolls(self, number: i64) -> El {
        self.edit_text(|t| t.rolls = Some(number))
    }

    pub fn tracking(self, v: f64) -> El {
        self.edit_text(|t| t.tracking = v)
    }

    pub fn small(mut self) -> El {
        match &mut self.kind {
            Kind::Button(b) => b.small = true,
            Kind::Popup(p) => p.small = true,
            Kind::Segments(s) => s.small = true,
            _ => {}
        }
        self
    }

    pub fn enabled(mut self, on: bool) -> El {
        match &mut self.kind {
            Kind::Button(b) => b.enabled = on,
            Kind::Popup(p) => p.enabled = on,
            Kind::Field(f) => f.enabled = on,
            _ => {}
        }
        self
    }

    pub fn quiet(mut self) -> El {
        if let Kind::Popup(p) = &mut self.kind {
            p.quiet = true;
        }
        self
    }

    pub fn prominent(self) -> El {
        self.with_button(|b| b.look = ButtonLook::Prominent)
    }

    pub fn tint(self, c: Color) -> El {
        self.with_button(|b| b.tint = Some(c))
    }

    pub fn link(self) -> El {
        self.with_button(|b| b.look = ButtonLook::Link)
    }

    pub fn with_symbol(self, name: &'static str) -> El {
        self.with_button(|b| b.symbol = Some(name))
    }

    pub fn on_return(self) -> El {
        self.with_button(|b| b.shortcut = Shortcut::Return)
    }

    pub fn on_escape(self) -> El {
        self.with_button(|b| b.shortcut = Shortcut::Escape)
    }

    pub fn tip(mut self, tip: impl Fn(Size, Point) -> Option<(Point, El)> + 'static) -> El {
        if let Kind::Canvas(c) = &mut self.kind {
            c.tip = Some(Rc::new(tip));
        }
        self
    }

    pub fn canvas_height(mut self, f: impl Fn(f64) -> f64 + 'static) -> El {
        if let Kind::Canvas(c) = &mut self.kind {
            c.height = Rc::new(f);
        }
        self
    }

    pub fn pad(self, top: f64, left: f64, bottom: f64, right: f64) -> El {
        let priority = self.priority;
        let insets = Insets {
            top,
            left,
            bottom,
            right,
        };
        El::from(Kind::Pad {
            insets,
            child: Box::new(self),
        })
        .priority(priority)
    }

    pub fn pad_all(self, v: f64) -> El {
        self.pad(v, v, v, v)
    }

    pub fn pad_xy(self, x: f64, y: f64) -> El {
        self.pad(y, x, y, x)
    }

    pub fn framed(self, spec: FrameSpec, x: Align, y: Align) -> El {
        let priority = self.priority;
        El::from(Kind::Frame {
            spec,
            x,
            y,
            child: Box::new(self),
        })
        .priority(priority)
    }

    pub fn frame(self, w: f64, h: f64) -> El {
        self.framed(
            FrameSpec {
                w: Some(w),
                h: Some(h),
                ..Default::default()
            },
            Align::Center,
            Align::Center,
        )
    }

    pub fn width(self, w: f64, align: Align) -> El {
        self.framed(
            FrameSpec {
                w: Some(w),
                ..Default::default()
            },
            align,
            Align::Center,
        )
    }

    pub fn height(self, h: f64) -> El {
        self.framed(
            FrameSpec {
                h: Some(h),
                ..Default::default()
            },
            Align::Center,
            Align::Center,
        )
    }

    pub fn max_width(self, w: f64, align: Align) -> El {
        self.framed(
            FrameSpec {
                max_w: Some(w),
                ..Default::default()
            },
            align,
            Align::Center,
        )
    }

    pub fn min_width(self, w: f64, align: Align) -> El {
        self.framed(
            FrameSpec {
                min_w: Some(w),
                ..Default::default()
            },
            align,
            Align::Center,
        )
    }

    pub fn min_height(self, h: f64) -> El {
        self.framed(
            FrameSpec {
                min_h: Some(h),
                ..Default::default()
            },
            Align::Center,
            Align::Center,
        )
    }

    pub fn wide(self, align: Align) -> El {
        self.max_width(f64::INFINITY, align)
    }

    /// In the middle of everything it is offered.
    pub fn centered(self) -> El {
        let all = FrameSpec {
            max_w: Some(f64::INFINITY),
            max_h: Some(f64::INFINITY),
            ..Default::default()
        };
        self.framed(all, Align::Center, Align::Center)
    }

    pub fn natural(self) -> El {
        let priority = self.priority;
        El::from(Kind::Natural {
            child: Box::new(self),
        })
        .priority(priority)
    }

    pub fn panel(self, look: Look, act: Act) -> El {
        let priority = self.priority;
        El::from(Kind::Panel {
            look,
            act,
            child: Box::new(self),
        })
        .priority(priority)
    }

    pub fn background(self, color: Color, radius: f64) -> El {
        self.panel(
            Look {
                fill: Some(color),
                radius,
                ..Look::default()
            },
            Act::default(),
        )
    }

    /// Adds to this panel's behavior, or wraps one around.
    pub fn act(mut self, f: impl FnOnce(&mut Act)) -> El {
        if let Kind::Panel { act, .. } = &mut self.kind {
            f(act);
            return self;
        }
        let mut act = Act::default();
        f(&mut act);
        self.panel(Look::default(), act)
    }

    pub fn look(mut self, f: impl FnOnce(&mut Look)) -> El {
        if let Kind::Panel { look, .. } = &mut self.kind {
            f(look);
            return self;
        }
        let mut look = Look::default();
        f(&mut look);
        self.panel(look, Act::default())
    }

    /// Shown when the pointer rests here.
    pub fn help(self, s: impl Into<String>) -> El {
        let s = s.into();
        if s.is_empty() {
            return self;
        }
        self.act(|a| a.help = Some(s))
    }

    pub fn on_click(self, f: impl Fn() + 'static) -> El {
        self.act(|a| a.click = Some(Rc::new(f)))
    }

    pub fn context(self, f: impl Fn() -> Vec<MenuItem> + 'static) -> El {
        self.act(|a| a.context = Some(Rc::new(f)))
    }

    pub fn drop_menu(self, f: impl Fn() -> Vec<MenuItem> + 'static) -> El {
        self.act(|a| a.drop = Some(Rc::new(f)))
    }

    pub fn label(self, s: impl Into<String>) -> El {
        self.act(|a| a.label = Some(s.into()))
    }
}
