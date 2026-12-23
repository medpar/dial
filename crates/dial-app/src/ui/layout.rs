//! Turns a tree of `El` into frames. Only things that are drawn or clicked
//! become views; stacks, padding and frames dissolve into positions.

use super::el::*;
use super::style::*;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Sizes only the system knows.
pub trait Measure {
    /// Text wrapped to `width`, or on as few lines as it has.
    fn text(&self, t: &Text, width: Option<f64>) -> Size;
    fn line_height(&self, f: Font) -> f64;
    /// From the top of a line to its baseline.
    fn ascent(&self, f: Font) -> f64;
    fn symbol(&self, s: &Symbol) -> Size;
    /// A native control at its natural size.
    fn control(&self, k: &Kind) -> Size;
    /// Device pixels per point.
    fn scale(&self) -> f64;
    /// How much lower than the middle of a line a switch sits.
    fn switch_drop(&self) -> f64 {
        0.5
    }
    /// What a page that scrolls leaves free on both sides.
    fn scroll_margin(&self) -> f64 {
        0.0
    }
}

type Dim = Option<f64>;

/// Something that becomes a native view.
pub struct Placed<'a> {
    pub frame: Rect,
    /// The same thing keeps its number from one drawing to the next.
    pub id: u64,
    pub el: &'a El,
    pub children: Vec<Placed<'a>>,
    /// The full size of what scrolls.
    pub content: Size,
    /// The part of it that should be in view.
    pub show: Option<Rect>,
}

pub fn size_of(el: &El, w: Dim, h: Dim, m: &dyn Measure) -> Size {
    if let Some(s) = el.sizes.borrow().iter().find(|s| s.0 == w && s.1 == h) {
        return s.2;
    }
    let s = compute(el, w, h, m);
    el.sizes.borrow_mut().push((w, h, s));
    s
}

fn greedy(v: Dim) -> f64 {
    v.unwrap_or(10.0)
}

fn compute(el: &El, w: Dim, h: Dim, m: &dyn Measure) -> Size {
    match &el.kind {
        Kind::Empty => size(0.0, 0.0),
        Kind::Greedy | Kind::Scroll { .. } => size(greedy(w), greedy(h)),
        Kind::Spacer { min } => size(*min, *min),
        Kind::Text(t) => m.text(t, w.filter(|w| w.is_finite())),
        Kind::Symbol(s) => m.symbol(s),
        Kind::Canvas(c) => {
            let w = greedy(w);
            size(w, if w.is_finite() { (c.height)(w) } else { 0.0 })
        }
        Kind::Field(_) => size(w.unwrap_or(120.0), m.control(&el.kind).h),
        Kind::Segments(_) => {
            let s = m.control(&el.kind);
            size(w.filter(|w| w.is_finite()).unwrap_or(s.w).max(s.w), s.h)
        }
        // Lies on top of what the form shows for it.
        Kind::Popup(p) if p.quiet => size(w.unwrap_or(0.0), 20.0),
        Kind::Spinner { .. }
        | Kind::Button(_)
        | Kind::Popup(_)
        | Kind::Switch(_)
        | Kind::DayPicker(_) => m.control(&el.kind),
        Kind::Panel { child, .. } => size_of(child, w, h, m),
        Kind::Natural { child } => size_of(child, None, h, m),
        Kind::Share {
            fraction,
            min,
            child,
        } => {
            let w = greedy(w);
            let part = (w * fraction).max(*min).min(w);
            size(part, size_of(child, Some(part), h, m).h)
        }
        Kind::Pad { insets, child } => {
            let (x, y) = (insets.left + insets.right, insets.top + insets.bottom);
            let s = size_of(
                child,
                w.map(|w| (w - x).max(0.0)),
                h.map(|h| (h - y).max(0.0)),
                m,
            );
            size(s.w + x, s.h + y)
        }
        Kind::Frame { spec, child, .. } => {
            let (cw, ch) = frame_offer(spec, w, h);
            let s = size_of(child, cw, ch, m);
            size(
                spec.w
                    .unwrap_or_else(|| framed(w, s.w, spec.min_w, spec.max_w)),
                spec.h
                    .unwrap_or_else(|| framed(h, s.h, spec.min_h, spec.max_h)),
            )
        }
        Kind::Layers { children, .. } => children.iter().fold(size(0.0, 0.0), |a, c| {
            let s = size_of(c, w, h, m);
            size(a.w.max(s.w), a.h.max(s.h))
        }),
        Kind::Stack {
            axis,
            spacing,
            align,
            children,
        } => {
            let shown = visible(children);
            let sizes = stack_sizes(*axis, *spacing, &shown, w, h, m);
            let gaps = spacing * shown.len().saturating_sub(1) as f64;
            match axis {
                Axis::Row => {
                    let (above, below) = extents(*align, &shown, &sizes, m);
                    size(sizes.iter().map(|s| s.w).sum::<f64>() + gaps, above + below)
                }
                Axis::Column => size(
                    sizes.iter().map(|s| s.w).fold(0.0, f64::max),
                    sizes.iter().map(|s| s.h).sum::<f64>() + gaps,
                ),
            }
        }
        Kind::Flow {
            spacing,
            line_spacing,
            children,
        } => {
            let (at, used) = flow_positions(children, *spacing, *line_spacing, w, m);
            let bottom = children
                .iter()
                .zip(&at)
                .map(|(c, p)| p.y + size_of(c, None, None, m).h)
                .fold(0.0, f64::max);
            size(used, bottom)
        }
        Kind::Grid {
            min,
            spacing,
            line_spacing,
            children,
        } => {
            let w = w.filter(|w| w.is_finite()).unwrap_or(*min);
            let (cols, col) = columns(w, *min, *spacing);
            let rows = grid_rows(children, cols, col, m);
            let gaps = line_spacing * rows.len().saturating_sub(1) as f64;
            size(w, rows.iter().sum::<f64>() + gaps)
        }
        Kind::Fits { options } => {
            choose(options, w, m).map_or(size(0.0, 0.0), |c| size_of(c, w, h, m))
        }
    }
}

fn frame_offer(spec: &FrameSpec, w: Dim, h: Dim) -> (Dim, Dim) {
    let offer = |fixed: Dim, given: Dim, min: Dim, max: Dim| {
        fixed.or_else(|| given.map(|v| v.min(max.unwrap_or(f64::INFINITY)).max(min.unwrap_or(0.0))))
    };
    (
        offer(spec.w, w, spec.min_w, spec.max_w),
        offer(spec.h, h, spec.min_h, spec.max_h),
    )
}

fn framed(offer: Dim, child: f64, min: Dim, max: Dim) -> f64 {
    if min.is_none() && max.is_none() {
        return child;
    }
    let want = match max {
        Some(_) => offer.unwrap_or(child),
        None => child,
    };
    want.min(max.unwrap_or(f64::INFINITY))
        .max(min.unwrap_or_else(|| child.min(want)))
}

fn visible(children: &[El]) -> Vec<&El> {
    children
        .iter()
        .filter(|c| !matches!(c.kind, Kind::Empty))
        .collect()
}

/// Least flexible first, each is offered an equal part of what is left.
fn stack_sizes(
    axis: Axis,
    spacing: f64,
    children: &[&El],
    w: Dim,
    h: Dim,
    m: &dyn Measure,
) -> Vec<Size> {
    let ask = |el: &El, main: Dim| match (axis, &el.kind) {
        // A spacer only stretches along the stack.
        (Axis::Row, Kind::Spacer { min }) => size(main.unwrap_or(*min).max(*min), 0.0),
        (Axis::Column, Kind::Spacer { min }) => size(0.0, main.unwrap_or(*min).max(*min)),
        (Axis::Row, _) => size_of(el, main, h, m),
        (Axis::Column, _) => size_of(el, w, main, m),
    };
    let main_of = |s: Size| if axis == Axis::Row { s.w } else { s.h };
    let Some(total) = (if axis == Axis::Row { w } else { h }) else {
        return children.iter().map(|c| ask(c, None)).collect();
    };
    if total.is_infinite() {
        return children.iter().map(|c| ask(c, Some(total))).collect();
    }
    let mut left = total - spacing * children.len().saturating_sub(1) as f64;
    // (priority, stretch, index, least)
    let mut order: Vec<(i32, f64, usize, f64)> = children
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let least = main_of(ask(c, Some(0.0)));
            let most = main_of(ask(c, Some(f64::INFINITY)));
            let priority = if matches!(c.kind, Kind::Spacer { .. }) {
                i32::MIN
            } else {
                c.priority
            };
            (priority, most - least, i, least)
        })
        .collect();
    order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut sizes = vec![Size::default(); children.len()];
    for (n, (priority, _, i, _)) in order.iter().enumerate() {
        let rest = &order[n..];
        let peers = rest.iter().take_while(|o| o.0 == *priority).count();
        let reserved: f64 = rest[peers..].iter().map(|o| o.3).sum();
        let s = ask(
            children[*i],
            Some(((left - reserved) / peers as f64).max(0.0)),
        );
        sizes[*i] = s;
        left -= main_of(s);
    }
    sizes
}

/// From the top of `el` to the middle, or the baseline, of its first line.
fn guide(align: Align, el: &El, s: Size, m: &dyn Measure) -> f64 {
    let line = |f: Font| match align {
        Align::Baseline => m.ascent(f),
        _ => m.line_height(f) / 2.0,
    };
    match &el.kind {
        Kind::Text(t) => line(t.font()),
        Kind::Pad { insets, child } => {
            let inner = size(
                (s.w - insets.left - insets.right).max(0.0),
                (s.h - insets.top - insets.bottom).max(0.0),
            );
            insets.top + guide(align, child, inner, m)
        }
        Kind::Panel { child, .. } | Kind::Natural { child } => guide(align, child, s, m),
        Kind::Stack {
            axis: Axis::Column,
            children,
            ..
        } => visible(children).first().map_or(s.h / 2.0, |c| {
            guide(align, c, size_of(c, Some(s.w), None, m), m)
        }),
        Kind::Stack {
            axis: Axis::Row,
            spacing,
            align: own,
            children,
        } => {
            let shown = visible(children);
            let sizes = stack_sizes(Axis::Row, *spacing, &shown, Some(s.w), Some(s.h), m);
            let (above, below) = extents(*own, &shown, &sizes, m);
            let text = shown.iter().zip(&sizes).find(|(c, _)| has_line(c));
            text.map_or(s.h / 2.0, |(c, cs)| {
                cross(*own, c, *cs, above, above + below, m) + guide(align, c, *cs, m)
            })
        }
        _ if align == Align::Baseline => s.h / 2.0 + 4.5,
        // Their shadow or another text size moves them down.
        Kind::Button(_) if align == Align::LeadingLine => s.h / 2.0 - 1.0,
        Kind::Switch(_) if align == Align::LeadingLine => s.h / 2.0 - m.switch_drop(),
        _ => s.h / 2.0,
    }
}

fn has_line(el: &El) -> bool {
    match &el.kind {
        Kind::Text(_) | Kind::Button(_) => true,
        Kind::Pad { child, .. }
        | Kind::Panel { child, .. }
        | Kind::Natural { child }
        | Kind::Frame { child, .. } => has_line(child),
        Kind::Stack { children, .. } => children.iter().any(has_line),
        _ => false,
    }
}

/// How far a row reaches above and below its alignment line.
fn extents(align: Align, children: &[&El], sizes: &[Size], m: &dyn Measure) -> (f64, f64) {
    match align {
        Align::FirstLine | Align::LeadingLine | Align::Baseline => {
            let mut reach = (0.0, 0.0);
            for (i, (c, s)) in children.iter().zip(sizes).enumerate() {
                if matches!(c.kind, Kind::Spacer { .. }) {
                    continue;
                }
                let g = guide(align, c, *s, m);
                if i == 0 || align != Align::LeadingLine {
                    reach.0 = f64::max(reach.0, g);
                }
                reach.1 = f64::max(reach.1, s.h - g);
            }
            reach
        }
        _ => (0.0, sizes.iter().map(|s| s.h).fold(0.0, f64::max)),
    }
}

/// Where a row's child starts, down from the row's top.
fn cross(align: Align, el: &El, s: Size, above: f64, height: f64, m: &dyn Measure) -> f64 {
    match align {
        Align::FirstLine | Align::LeadingLine | Align::Baseline => above - guide(align, el, s, m),
        _ => along(align, s.h, height),
    }
}

fn along(align: Align, item: f64, room: f64) -> f64 {
    match align {
        Align::Center => (room - item) / 2.0,
        Align::End => room - item,
        _ => 0.0,
    }
}

fn flow_positions(
    children: &[El],
    spacing: f64,
    line_spacing: f64,
    w: Dim,
    m: &dyn Measure,
) -> (Vec<Point>, f64) {
    let room = w.unwrap_or(f64::INFINITY);
    let (mut x, mut y, mut line, mut used) = (0.0, 0.0, 0.0f64, 0.0f64);
    let mut at = Vec::new();
    for c in children {
        let s = size_of(c, None, None, m);
        if x > 0.0 && x + s.w > room {
            x = 0.0;
            y += line + line_spacing;
            line = 0.0;
        }
        at.push(point(x, y));
        used = used.max(x + s.w);
        x += s.w + spacing;
        line = line.max(s.h);
    }
    (at, used.min(room))
}

fn columns(w: f64, min: f64, spacing: f64) -> (usize, f64) {
    let n = ((w + spacing) / (min + spacing)).floor().max(1.0);
    (n as usize, (w - spacing * (n - 1.0)) / n)
}

fn grid_rows(children: &[El], cols: usize, col: f64, m: &dyn Measure) -> Vec<f64> {
    let tallest = |r: &[El]| {
        r.iter()
            .map(|c| size_of(c, Some(col), None, m).h)
            .fold(0.0, f64::max)
    };
    children.chunks(cols).map(tallest).collect()
}

fn choose<'a>(options: &'a [El], w: Dim, m: &dyn Measure) -> Option<&'a El> {
    let fits = |c: &&El| w.is_none_or(|w| size_of(c, None, None, m).w <= w);
    options.iter().find(fits).or(options.last())
}

/// Hands out identities: explicit keys, or the how-manieth of its kind.
struct Scope {
    prefix: u64,
    seen: HashMap<u8, u32>,
}

impl Scope {
    fn new(prefix: u64) -> Scope {
        Scope {
            prefix,
            seen: HashMap::new(),
        }
    }

    fn keyed(&self, key: &str) -> u64 {
        hash((self.prefix, 0u8, key))
    }

    fn next(&mut self, tag: u8) -> u64 {
        let n = self.seen.entry(tag).or_default();
        *n += 1;
        hash((self.prefix, tag, *n))
    }
}

fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// Which native view stands for it; a view never turns into another sort.
pub fn tag(k: &Kind) -> u8 {
    match k {
        Kind::Panel { look, .. } if look.material => 2,
        Kind::Panel { .. } => 1,
        Kind::Scroll { .. } => 3,
        Kind::Text(_) => 4,
        Kind::Symbol(_) => 5,
        Kind::Spinner { small } => 6 + u8::from(*small),
        Kind::Button(b) => match (b.menu.is_some(), b.look) {
            (true, _) => 8,
            (_, ButtonLook::Link) => 9,
            (_, ButtonLook::Prominent) => 10,
            _ => 11,
        },
        Kind::Popup(_) => 12,
        Kind::Segments(_) => 13,
        Kind::Switch(_) => 14,
        Kind::Field(f) => match (f.look, f.secret) {
            (FieldLook::Search, _) => 15,
            (_, true) => 16,
            (FieldLook::Row, _) => 17,
            _ => 18,
        },
        Kind::DayPicker(_) => 19,
        Kind::Canvas(_) => 20,
        _ => 0,
    }
}

/// Lays `el` out in `room` and returns its views.
pub fn place<'a>(el: &'a El, room: Size, m: &dyn Measure) -> Vec<Placed<'a>> {
    let mut out = Vec::new();
    let bounds = rect(0.0, 0.0, room.w, room.h);
    put(el, bounds, point(0.0, 0.0), &mut Scope::new(0), &mut out, m);
    number(&mut out);
    out
}

/// Siblings that asked for the same key still get their own identities.
fn number(views: &mut [Placed]) {
    let mut seen = HashSet::new();
    for v in views {
        while !seen.insert(v.id) {
            v.id = hash((v.id, 1u8));
        }
    }
}

/// `at` is where the child starts; `origin` is where its parent view does.
fn put<'a>(
    el: &'a El,
    at: Rect,
    origin: Point,
    scope: &mut Scope,
    out: &mut Vec<Placed<'a>>,
    m: &dyn Measure,
) {
    let mut own;
    let scope = match (&el.key, tag(&el.kind)) {
        (Some(k), 0) => {
            own = Scope::new(scope.keyed(k));
            &mut own
        }
        _ => scope,
    };
    let child_at = |c: &El, x: f64, y: f64, w: Dim, h: Dim| {
        let s = size_of(c, w, h, m);
        rect(x, y, s.w, s.h)
    };
    match &el.kind {
        Kind::Empty | Kind::Spacer { .. } | Kind::Greedy => {}
        Kind::Pad { insets, child } => {
            let inner = rect(
                at.x + insets.left,
                at.y + insets.top,
                (at.w - insets.left - insets.right).max(0.0),
                (at.h - insets.top - insets.bottom).max(0.0),
            );
            put(child, inner, origin, scope, out, m);
        }
        Kind::Natural { child } => put(child, at, origin, scope, out, m),
        Kind::Share { child, .. } => put(child, at, origin, scope, out, m),
        Kind::Frame { spec, x, y, child } => {
            let (w, h) = frame_offer(spec, Some(at.w), Some(at.h));
            let s = size_of(child, w, h, m);
            let inner = rect(
                at.x + along(*x, s.w, at.w),
                at.y + along(*y, s.h, at.h),
                s.w,
                s.h,
            );
            put(child, inner, origin, scope, out, m);
        }
        Kind::Layers { x, y, children } => {
            for c in children {
                let s = size_of(c, Some(at.w), Some(at.h), m);
                let inner = rect(
                    at.x + along(*x, s.w, at.w),
                    at.y + along(*y, s.h, at.h),
                    s.w,
                    s.h,
                );
                put(c, inner, origin, scope, out, m);
            }
        }
        Kind::Stack {
            axis,
            spacing,
            align,
            children,
        } => {
            let shown = visible(children);
            let sizes = stack_sizes(*axis, *spacing, &shown, Some(at.w), Some(at.h), m);
            let (above, below) = extents(*align, &shown, &sizes, m);
            // Centered as a whole when it turned out smaller than its frame.
            let top = at.y + ((at.h - above - below) / 2.0).max(0.0);
            let (mut x, mut y) = (at.x, at.y);
            for (c, s) in shown.iter().zip(&sizes) {
                match axis {
                    Axis::Row => {
                        let dy = cross(*align, c, *s, above, above + below, m);
                        put(c, rect(x, top + dy, s.w, s.h), origin, scope, out, m);
                        x += s.w + spacing;
                    }
                    Axis::Column => {
                        put(
                            c,
                            rect(at.x + along(*align, s.w, at.w), y, s.w, s.h),
                            origin,
                            scope,
                            out,
                            m,
                        );
                        y += s.h + spacing;
                    }
                }
            }
        }
        Kind::Flow {
            spacing,
            line_spacing,
            children,
        } => {
            let (points, _) = flow_positions(children, *spacing, *line_spacing, Some(at.w), m);
            for (c, p) in children.iter().zip(points) {
                put(
                    c,
                    child_at(c, at.x + p.x, at.y + p.y, None, None),
                    origin,
                    scope,
                    out,
                    m,
                );
            }
        }
        Kind::Grid {
            min,
            spacing,
            line_spacing,
            children,
        } => {
            let (cols, col) = columns(at.w, *min, *spacing);
            let mut y = at.y;
            for (r, h) in children.chunks(cols).zip(grid_rows(children, cols, col, m)) {
                for (i, c) in r.iter().enumerate() {
                    let x = at.x + (col + spacing) * i as f64;
                    put(c, child_at(c, x, y, Some(col), None), origin, scope, out, m);
                }
                y += h + line_spacing;
            }
        }
        Kind::Fits { options } => {
            if let Some(c) = choose(options, Some(at.w), m) {
                put(c, at, origin, scope, out, m);
            }
        }
        _ => {
            let id = match &el.key {
                Some(k) => scope.keyed(k),
                None => scope.next(tag(&el.kind)),
            };
            let mut children = Vec::new();
            let mut content = size(at.w, at.h);
            let mut show = None;
            match &el.kind {
                Kind::Panel { child, .. } => {
                    put(
                        child,
                        at,
                        point(at.x, at.y),
                        &mut Scope::new(id),
                        &mut children,
                        m,
                    );
                }
                Kind::Scroll {
                    show: key, child, ..
                } => {
                    let margin = m.scroll_margin();
                    let w = (at.w - 2.0 * margin).max(0.0);
                    let s = size_of(child, Some(w), None, m);
                    content = size(at.w, s.h.max(at.h));
                    let inner = rect(margin, 0.0, w, s.h);
                    put(
                        child,
                        inner,
                        point(0.0, 0.0),
                        &mut Scope::new(id),
                        &mut children,
                        m,
                    );
                    let wanted = |p: &&Placed| key.is_some() && p.el.key == *key;
                    show = children.iter().find(wanted).map(|p| p.frame);
                }
                _ => {}
            }
            let frame = snap(
                rect(at.x - origin.x, at.y - origin.y, at.w, at.h),
                m.scale(),
            );
            number(&mut children);
            out.push(Placed {
                frame,
                id,
                el,
                children,
                content,
                show,
            });
        }
    }
}

/// Edges on whole device pixels, so lines and text stay sharp.
fn snap(r: Rect, scale: f64) -> Rect {
    let px = |v: f64| (v * scale).round() / scale;
    let (x, y) = (px(r.x), px(r.y));
    // Text may never lose a fraction of its width, or it would wrap.
    rect(
        x,
        y,
        ((r.w * scale) - 0.01).ceil() / scale,
        ((r.h * scale) - 0.01).ceil() / scale,
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Every character is half as wide as its font is tall.
    pub struct Fake;

    impl Measure for Fake {
        fn text(&self, t: &Text, width: Option<f64>) -> Size {
            let font = t.font();
            let natural = t.string().chars().count() as f64 * font.size / 2.0;
            let line = self.line_height(font);
            match width {
                Some(w) if w < natural => {
                    let lines = (natural / w.max(1.0))
                        .ceil()
                        .min(t.lines.unwrap_or(usize::MAX) as f64);
                    size(w, lines * line)
                }
                _ => size(natural, line),
            }
        }

        fn line_height(&self, f: Font) -> f64 {
            (f.size * 1.25).round()
        }

        fn ascent(&self, f: Font) -> f64 {
            f.size
        }

        fn symbol(&self, s: &Symbol) -> Size {
            size(s.size, s.size)
        }

        fn control(&self, k: &Kind) -> Size {
            match k {
                Kind::Button(b) => size(
                    b.title.chars().count() as f64 * 6.5 + 24.0,
                    if b.small { 20.0 } else { 24.0 },
                ),
                Kind::Switch(_) => size(36.0, 16.0),
                Kind::Popup(_) => size(100.0, 22.0),
                Kind::Spinner { small } => {
                    if *small {
                        size(10.0, 10.0)
                    } else {
                        size(16.0, 16.0)
                    }
                }
                _ => size(80.0, 22.0),
            }
        }

        fn scale(&self) -> f64 {
            1.0
        }
    }

    fn frames(el: &El, w: f64, h: f64) -> Vec<Rect> {
        place(el, size(w, h), &Fake)
            .iter()
            .map(|p| p.frame)
            .collect()
    }

    fn block(w: f64, h: f64) -> El {
        fill(PRIMARY, 0.0).frame(w, h)
    }

    #[test]
    fn spacers_push_apart() {
        let el = row(
            8.0,
            Align::Center,
            vec![block(20.0, 10.0), spacer(4.0), block(30.0, 20.0)],
        );
        assert_eq!(
            frames(&el, 200.0, 20.0),
            [rect(0.0, 5.0, 20.0, 10.0), rect(170.0, 0.0, 30.0, 20.0)]
        );
    }

    #[test]
    fn long_text_gives_way_to_fixed_things() {
        let name = text("a very long account name indeed").middle();
        let el = row(
            10.0,
            Align::Center,
            vec![name, spacer(4.0), block(50.0, 10.0)],
        );
        let f = frames(&el, 150.0, 20.0);
        assert_eq!(f[0].w, 76.0);
        assert_eq!(f[1].x, 100.0);
    }

    #[test]
    fn higher_priority_keeps_its_width() {
        let short = |p| text("twenty characters ok").lines(1).priority(p);
        let el = row(0.0, Align::Center, vec![short(0), short(1)]);
        let f = frames(&el, 150.0, 20.0);
        assert_eq!((f[0].w, f[1].w), (20.0, 130.0));
    }

    #[test]
    fn columns_stack_and_pad() {
        let el = column(
            5.0,
            Align::Start,
            vec![block(20.0, 10.0), empty(), block(30.0, 10.0)],
        )
        .pad_all(10.0);
        assert_eq!(size_of(&el, Some(100.0), None, &Fake), size(50.0, 45.0));
        assert_eq!(frames(&el, 100.0, 45.0)[1], rect(10.0, 25.0, 30.0, 10.0));
    }

    #[test]
    fn panels_hold_what_is_inside_them() {
        let el = block(10.0, 10.0)
            .pad_all(6.0)
            .background(PRIMARY, 4.0)
            .pad_all(20.0);
        let placed = place(&el, size(62.0, 62.0), &Fake);
        assert_eq!(placed[0].frame, rect(20.0, 20.0, 22.0, 22.0));
        assert_eq!(placed[0].children[0].frame, rect(6.0, 6.0, 10.0, 10.0));
    }

    #[test]
    fn first_lines_meet() {
        let words = column(
            2.0,
            Align::Start,
            vec![text("Title"), text("detail").font(SMALL)],
        );
        let el = row(8.0, Align::FirstLine, vec![words, button("Go", || {})]);
        // The button is 24 high around the middle of a 16-high title.
        assert_eq!(
            size_of(&el, Some(300.0), None, &Fake).h,
            4.0 + 16.0 + 2.0 + 14.0
        );
        let f = frames(&el, 300.0, 36.0);
        assert_eq!((f[0].y, f[2].y), (4.0, 0.0));
    }

    #[test]
    fn controls_stick_out_of_their_row() {
        let el = row(
            8.0,
            Align::LeadingLine,
            vec![text("Title"), button("Go", || {})],
        );
        assert_eq!(size_of(&el, Some(300.0), None, &Fake).h, 21.0);
        let f = frames(&el, 300.0, 21.0);
        assert_eq!((f[0].y, f[1].y), (0.0, -3.0));
    }

    #[test]
    fn meters_fill_a_share() {
        let el = meter(0.25, TERTIARY, PRIMARY, 5.0, 4.0);
        let f = frames(&el, 200.0, 5.0);
        assert_eq!((f[0].w, f[1].w), (200.0, 50.0));
        assert_eq!(
            frames(&meter(0.001, TERTIARY, PRIMARY, 5.0, 4.0), 200.0, 5.0)[1].w,
            4.0
        );
        assert_eq!(
            frames(&meter(0.0, TERTIARY, PRIMARY, 5.0, 4.0), 200.0, 5.0)[1].w,
            0.0
        );
    }

    #[test]
    fn grids_fit_columns() {
        let el = grid(
            138.0,
            14.0,
            16.0,
            (0..6).map(|_| block(10.0, 40.0)).collect(),
        );
        assert_eq!(size_of(&el, Some(602.0), None, &Fake).h, 96.0);
        assert_eq!(frames(&el, 602.0, 96.0)[4], rect(0.0, 56.0, 10.0, 40.0));
    }

    #[test]
    fn identity_survives_new_neighbors() {
        let ids = |notice: bool| {
            let mut c = vec![];
            if notice {
                c.push(fill(PRIMARY, 0.0).height(10.0));
            }
            c.push(text("a").keyed("name"));
            c.push(column(0.0, Align::Start, vec![text("b")]).keyed("rest"));
            let el = column(0.0, Align::Start, c);
            place(&el, size(50.0, 50.0), &Fake)
                .iter()
                .rev()
                .take(2)
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(true), ids(false));
    }

    #[test]
    fn scrolling_content_keeps_its_height() {
        let el = scroll(block(10.0, 900.0));
        let p = place(&el, size(100.0, 300.0), &Fake);
        assert_eq!((p[0].frame.h, p[0].content.h), (300.0, 900.0));
    }

    #[test]
    fn frames_stretch_only_when_told() {
        let el = text("ab").wide(Align::End);
        assert_eq!(frames(&el, 100.0, 16.0)[0].x, 87.0);
        let el = text("ab").min_width(40.0, Align::End);
        assert_eq!(size_of(&el, Some(100.0), None, &Fake).w, 40.0);
        assert_eq!(size_of(&el, None, None, &Fake).w, 40.0);
        let el = text("ab").max_width(5.0, Align::Start);
        assert_eq!(size_of(&el, Some(100.0), None, &Fake).w, 5.0);
    }
}
