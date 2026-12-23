//! Grouped forms, laid out the way System Settings does it.

use super::el::*;
use super::style::*;
use std::rc::Rc;

/// Around the form, and between a box and the next section's header.
const MARGIN: f64 = 20.0;
const HEADER_GAP: f64 = 30.0;
/// Between boxes, and between a box and its own header or footer.
const GAP: f64 = 10.0;
/// Inside a box, around each row.
const ROW: f64 = 10.0;

const BOX: Color = rgba(0x0000_0004, 0xffff_ff04);
const EDGE: Color = rgba(0x0000_0010, 0xffff_ff1e);
const LINE: Color = rgba(0x0000_000c, 0xffff_ff0c);

#[derive(Default)]
pub struct Section {
    header: Option<El>,
    rows: Vec<El>,
    footer: Option<El>,
    /// The footer starts where the box does.
    flush: bool,
}

pub fn section(rows: Vec<El>) -> Section {
    Section {
        rows,
        ..Section::default()
    }
}

impl Section {
    pub fn header(mut self, mut el: El) -> Section {
        el.each(&mut |k| {
            if let Kind::Button(b) = k {
                b.heading = b.look != ButtonLook::Link;
            }
        });
        self.header = Some(el);
        self
    }

    pub fn titled(self, s: impl Into<String>) -> Section {
        self.header(heading(s))
    }

    pub fn footer(mut self, el: El) -> Section {
        self.footer = Some(el);
        self
    }

    /// Small print as wide as the box.
    pub fn wide_note(mut self, s: impl Into<String>) -> Section {
        self.flush = true;
        self.footer(small_note(s).wide(Align::Start))
    }

    pub fn note(self, s: impl Into<String>) -> Section {
        self.footer(small_note(s).text_align(Align::End))
    }
}

pub fn heading(s: impl Into<String>) -> El {
    text(s).font(BODY_STRONG)
}

/// Small print that wraps.
pub fn small_note(s: impl Into<String>) -> El {
    text(s).font(SMALL).color(SECONDARY)
}

/// The sections in one column. It doesn't scroll by itself.
pub fn form(sections: Vec<Section>) -> El {
    let mut out: Vec<El> = Vec::new();
    let mut footed = false;
    for (i, s) in sections.into_iter().enumerate() {
        let gap = match (i, &s.header) {
            (0, _) => 0.0,
            (_, Some(_)) => HEADER_GAP,
            _ if footed => HEADER_GAP,
            _ => GAP,
        };
        footed = s.footer.is_some();
        let mut parts = Vec::new();
        let beside = |el: El, side| el.wide(side).pad_xy(ROW, 0.0);
        parts.extend(s.header.map(|h| beside(h, Align::Start)));
        let rows: Vec<El> = s
            .rows
            .into_iter()
            .filter(|r| !matches!(r.kind, Kind::Empty))
            .collect();
        if !rows.is_empty() {
            parts.push(group(rows));
        }
        parts.extend(s.footer.map(|f| match s.flush {
            true if crate::sys::since_26() => f.pad(0.0, 0.0, 0.0, ROW),
            true => f,
            false if crate::sys::since_26() => f.wide(Align::End).pad(0.0, 0.0, 0.0, ROW),
            false => f.wide(Align::End).pad(0.0, ROW, 0.0, 0.0),
        }));
        out.push(
            column(GAP, Align::Start, parts)
                .pad(gap, 0.0, 0.0, 0.0)
                .keyed(format!("section{i}")),
        );
    }
    column(0.0, Align::Start, out).pad_all(MARGIN)
}

/// The same on a sheet, where it has a background and maybe a height of its
/// own.
pub fn form_page(sections: Vec<Section>, height: Option<f64>) -> El {
    let form = match height {
        Some(h) => form_of_height(sections, h),
        None => form(sections).wide(Align::Start),
    };
    form.background(TEXT_BACKGROUND, 0.0)
}

/// The sections at a height that doesn't follow from them.
pub fn form_of_height(sections: Vec<Section>, height: f64) -> El {
    let spec = FrameSpec {
        h: Some(height),
        max_w: Some(f64::INFINITY),
        ..FrameSpec::default()
    };
    form(sections).framed(spec, Align::Start, Align::Start)
}

/// Shows a control `by` points lower than its row would.
pub fn lowered(el: El, by: f64) -> El {
    // The frame hides the padding from the row.
    el.pad(by, 0.0, -by, 0.0)
        .framed(FrameSpec::default(), Align::Start, Align::Start)
}

/// One box with a line between its rows.
fn group(rows: Vec<El>) -> El {
    let mut out = Vec::new();
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            out.push(hairline(LINE).pad_xy(ROW, 0.0));
        }
        let priority = r.priority;
        out.push(
            r.wide(Align::Start)
                .pad_all(ROW)
                .priority(priority)
                .keyed(format!("row{i}")),
        );
    }
    column(0.0, Align::Start, out).panel(
        Look {
            fill: Some(BOX),
            radius: 6.0,
            border: Some(Border {
                color: EDGE,
                width: 0.5,
            }),
            ..Look::default()
        },
        Act::default(),
    )
}

/// A row with a name on the left and a control or value on the right, beside
/// the name's first line.
pub fn labeled(label: El, control: El) -> El {
    row(8.0, Align::LeadingLine, vec![label, spacer(8.0), control])
}

/// The same with a line of detail under the name.
pub fn detailed(label: El, detail: impl Into<String>, control: El) -> El {
    let words = vec![label, text(detail).font(SMALL).color(SECONDARY)];
    labeled(column(2.0, Align::Start, words), control)
}

/// Two lines on the right: the figure and what it means.
pub fn figure(value: El, detail: Option<String>) -> El {
    figure_in(SMALL.digits(), value, detail)
}

pub fn figure_in(font: Font, value: El, detail: Option<String>) -> El {
    let detail = detail.map_or(empty(), |d| text(d).font(font).color(SECONDARY).lines(1));
    column(2.0, Align::End, vec![value, detail])
}

pub fn toggle(label: &str, on: bool, flip: impl Fn(bool) + 'static) -> El {
    labeled(text(label), switch(label, on, flip))
}

pub fn text_row(
    label: &'static str,
    value: &str,
    placeholder: &str,
    change: impl Fn(String) + 'static,
) -> El {
    let edit = field(value, placeholder, change).edit_field(|f| f.look = FieldLook::Row);
    labeled(text(label), edit.priority(-1))
}

/// A menu of choices, each with a value.
pub fn picker<T: PartialEq + Clone + 'static>(
    label: &'static str,
    choices: Vec<(T, String)>,
    current: &T,
    pick: impl Fn(T) + 'static,
) -> El {
    let selected = choices.iter().position(|c| c.0 == *current);
    let (values, titles): (Vec<T>, Vec<String>) = choices.into_iter().unzip();
    let titles = titles
        .into_iter()
        .map(|t| if t.is_empty() { None } else { Some(t) })
        .collect();
    let values = Rc::new(values);
    popup(label, titles, selected, move |i| {
        if let Some(v) = values.get(i) {
            pick(v.clone());
        }
    })
}

pub fn picker_row<T: PartialEq + Clone + 'static>(
    label: &'static str,
    choices: Vec<(T, String)>,
    current: &T,
    enabled: bool,
    pick: impl Fn(T) + 'static,
) -> El {
    let name = text(label).color(if enabled { PRIMARY } else { TERTIARY });
    labeled(
        name,
        quiet_popup(
            picker(label, choices, current, pick)
                .quiet()
                .enabled(enabled),
        ),
    )
}

/// The choice as text with a badge, and an invisible popup over both.
fn quiet_popup(el: El) -> El {
    let Kind::Popup(p) = &el.kind else { return el };
    let chosen = p.selected.and_then(|i| p.items.get(i)?.clone());
    let color = if p.enabled { PRIMARY } else { TERTIARY };
    let look = row(
        3.0,
        Align::Start,
        vec![
            text(chosen.unwrap_or_default()).color(color).lines(1),
            // It hangs a little below the text without making the row higher.
            badge(color).pad(1.0, 0.0, -1.0, 2.0),
        ],
    );
    // The menu's own text starts 11 points into the popup.
    let over = el.pad(-1.0, -11.0, -3.0, 0.0);
    layers(Align::Start, Align::Center, vec![look, over]).natural()
}

/// The arrows AppKit puts on a popup that shows no border.
fn badge(arrows: Color) -> El {
    let ring = |inset: f64| {
        let side = 16.0 - 2.0 * inset;
        Shape::Round(rect(inset, inset, side, side), 4.0 - inset)
    };
    let arrow = |ends: f64, tip: f64| {
        Op::Stroke(
            Shape::Line(vec![point(5.25, ends), point(8.0, tip), point(10.75, ends)]),
            arrows,
            1.5,
        )
    };
    let ops = vec![
        Op::Fill(ring(0.0), rgba(0x0000_000d, 0xffff_ff1a)),
        Op::Stroke(ring(0.25), rgba(0x0000_0008, 0xffff_ff00), 0.5),
        Op::Stroke(ring(0.75), rgba(0x0000_0004, 0xffff_ff00), 0.5),
        arrow(6.0, 3.4),
        arrow(10.0, 12.6),
    ];
    canvas("", 16.0, move |_, _| ops.clone()).frame(16.0, 16.0)
}
