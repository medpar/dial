//! Charts for Tokens & Cost.

use super::el::*;
use super::parts::ink;
use super::style::*;
use crate::cal;
use crate::sys::{self, Template};
use crate::tokens::format as f;
use crate::tokens::{busiest_hour, Bucket, Dashboard, Metric, Series, SeriesId, Unit};
use std::rc::Rc;

/// Chart colors. Slots are used in this fixed order (validated for adjacent
/// pairs under color-vision deficiency in both modes); color follows the
/// entity, never its rank in the current view.
pub const SLOTS: [Color; 8] = [
    rgb(0x257DE0, 0x338CED), // blue
    rgb(0xF47230, 0xE76624), // orange
    rgb(0x00B894, 0x00A888), // aqua
    rgb(0xF2A600, 0xD28E05), // yellow
    rgb(0xEE7FAC, 0xE24D8B), // magenta
    rgb(0x008A17, 0x0AAC23), // green
    rgb(0x6A4CE2, 0x9887EF), // violet
    rgb(0xEC4647, 0xEB6263), // red
];
const OTHER: Color = rgb(0xB8B8B8, 0x5C5C5C);
const GRID: Color = PRIMARY.opacity(0.08);
const BASELINE: Color = PRIMARY.opacity(0.22);
pub const EMPTY: Color = PRIMARY.opacity(0.07);
/// One hue for magnitude; the step nearest "nothing" recedes into each surface.
const HEAT: [Color; 5] = [
    rgb(0xCCE3FD, 0x0F4A96),
    rgb(0x9DC8F7, 0x1B64BE),
    rgb(0x519CED, 0x257DE0),
    rgb(0x2370CD, 0x519CED),
    rgb(0x0F4A96, 0x9DC8F7),
];

pub fn series_color(slot: Option<usize>) -> Color {
    slot.and_then(|s| SLOTS.get(s)).copied().unwrap_or(OTHER)
}

const AXIS: Font = font(10.0, Weight::Regular);
const TICK: Font = font(9.0, Weight::Regular);
const TIP_WIDTH: f64 = 228.0;

fn nice_step(max: f64, ticks: usize) -> f64 {
    if max <= 0.0 {
        return 1.0;
    }
    let raw = max / ticks.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let steps = [1.0, 2.0, 2.5, 5.0];
    steps.into_iter().find(|s| raw / mag <= *s).unwrap_or(10.0) * mag
}

fn axis_value(v: f64, m: Metric, d: &Dashboard) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if m == Metric::Tokens {
        return f::axis_tokens(v);
    }
    let (x, sym) = (d.money(v), d.symbol());
    match x {
        x if x >= 10_000.0 => format!("{sym}{:.0}K", x / 1000.0),
        x if x >= 1000.0 => format!("{sym}{:.1}K", x / 1000.0),
        x if x >= 10.0 => format!("{sym}{x:.0}"),
        x if x >= 1.0 => format!("{sym}{x:.1}"),
        x => format!("{sym}{x:.2}"),
    }
}

/// Quantile bins, so one huge day doesn't wash the rest out.
struct Scale([f64; 4]);

impl Scale {
    fn new(values: impl IntoIterator<Item = f64>) -> Scale {
        let mut v: Vec<f64> = values.into_iter().filter(|v| *v > 0.0).collect();
        v.sort_by(f64::total_cmp);
        if v.is_empty() {
            return Scale([1.0, 2.0, 3.0, 4.0]);
        }
        Scale([0.2, 0.4, 0.6, 0.8].map(|p| v[((v.len() - 1) as f64 * p) as usize]))
    }

    fn color(&self, v: f64) -> Color {
        if v <= 0.0 {
            return EMPTY;
        }
        HEAT[self.0.iter().filter(|c| v > **c).count()]
    }
}

// Tooltip

fn tooltip(title: String, subtitle: Option<String>, rows: Vec<(Color, String, String)>) -> El {
    let mut parts = vec![text(title).font(SMALL_STRONG).color(GLASS_PRIMARY)];
    parts.extend(subtitle.map(|s| text(s).font(SMALL).color(GLASS_SECONDARY)));
    parts.extend(rows.into_iter().map(|(c, name, value)| {
        row(
            6.0,
            Align::Center,
            vec![
                fill(c, 2.0).frame(8.0, 8.0),
                text(name).font(SMALL).color(GLASS_PRIMARY).middle(),
                spacer(8.0),
                text(value)
                    .font(SMALL.digits())
                    .color(GLASS_PRIMARY)
                    .priority(1),
            ],
        )
    }));
    let look = Look {
        radius: 8.0,
        border: Some(Border {
            color: ink(0.1),
            width: 1.0,
        }),
        shadow: Some(Shadow {
            color: BLACK.opacity(0.14),
            radius: 8.0,
            y: 3.0,
        }),
        material: true,
        ..Look::default()
    };
    column(4.0, Align::Start, parts)
        .pad_xy(9.0, 7.0)
        .width(TIP_WIDTH, Align::Start)
        .panel(look, Act::default())
}

/// Beside `x`, on the side with more room.
fn tip_x(left: f64, right: f64, middle: f64, x: f64, limit: f64) -> f64 {
    if x > middle {
        (left - TIP_WIDTH).max(0.0)
    } else {
        right.min(limit)
    }
}

// Stacked bars over time

pub struct Bars {
    pub buckets: Vec<Bucket>,
    /// Bottom to top.
    pub series: Vec<Series>,
    pub unit: Unit,
    pub metric: Metric,
    pub dashboard: Rc<Dashboard>,
}

struct BarGeometry {
    plot: Rect,
    slot: f64,
    bar: f64,
    top: f64,
    step: f64,
}

impl BarGeometry {
    fn x(&self, i: usize) -> f64 {
        self.plot.x + self.slot * (i as f64 + 0.5)
    }

    fn y(&self, v: f64) -> f64 {
        self.plot.max_y() - v / self.top * self.plot.h
    }

    fn index(&self, x: f64, count: usize) -> Option<usize> {
        if count == 0 || x < self.plot.x - 4.0 || x > self.plot.max_x() + 4.0 {
            return None;
        }
        Some((((x - self.plot.x) / self.slot).max(0.0) as usize).min(count - 1))
    }
}

impl Bars {
    fn geometry(&self, s: Size) -> BarGeometry {
        let max = self.buckets.iter().map(|b| b.total).fold(0.0, f64::max);
        let step = nice_step(max, 3);
        let top = (step * (max / step).ceil()).max(step);
        let widest = (0..=(top / step).round() as usize)
            .map(|i| {
                axis_value(i as f64 * step, self.metric, &self.dashboard)
                    .chars()
                    .count()
            })
            .max()
            .unwrap_or(3);
        let left = widest as f64 * 6.4 + 8.0;
        let plot = rect(
            left,
            6.0,
            (s.w - left - 2.0).max(10.0),
            (s.h - 26.0).max(10.0),
        );
        let slot = plot.w / self.buckets.len().max(1) as f64;
        let bar = if slot >= 5.0 {
            (slot * 0.66).min(24.0)
        } else {
            (slot - 1.0).max(0.8)
        };
        BarGeometry {
            plot,
            slot,
            bar,
            top,
            step,
        }
    }

    fn draw(&self, s: Size, pointer: Option<Point>) -> Vec<Op> {
        let g = self.geometry(s);
        let hover = pointer.and_then(|p| g.index(p.x, self.buckets.len()));
        let mut ops = Vec::new();
        for i in 0..=(g.top / g.step).round() as usize {
            let v = i as f64 * g.step;
            let y = g.y(v).round() - 0.5;
            let line = Shape::Line(vec![point(g.plot.x, y), point(g.plot.max_x(), y)]);
            ops.push(Op::Stroke(line, if i == 0 { BASELINE } else { GRID }, 1.0));
            ops.push(Op::Text(
                axis_value(v, self.metric, &self.dashboard),
                AXIS.digits(),
                SECONDARY,
                point(g.plot.x - 6.0, y),
                Anchor::Trailing,
            ));
        }
        let room = ((g.plot.w / 68.0) as usize).max(2);
        let stride = self.buckets.len().div_ceil(room).max(1);
        for (i, b) in self.buckets.iter().enumerate().step_by(stride) {
            let x = g.x(i).min(g.plot.max_x() - 14.0).max(g.plot.x + 14.0);
            ops.push(Op::Text(
                f::axis_label(b, self.unit),
                AXIS,
                SECONDARY,
                point(x, g.plot.max_y() + 5.0),
                Anchor::Top,
            ));
        }
        for (i, b) in self
            .buckets
            .iter()
            .enumerate()
            .filter(|(_, b)| b.total > 0.0)
        {
            let dim = hover.is_some_and(|h| h != i);
            let value = |s: &Series| b.values.get(&s.id).copied().unwrap_or(0.0);
            let shown: Vec<&Series> = self.series.iter().filter(|s| value(s) > 0.0).collect();
            let mut sum = 0.0;
            for (k, s) in shown.iter().enumerate() {
                let (y0, y1) = (g.y(sum), g.y(sum + value(s)));
                sum += value(s);
                let mut r = rect(g.x(i) - g.bar / 2.0, y1, g.bar, y0 - y1);
                // A gap between stacked segments.
                if k > 0 && r.h > 3.0 {
                    r.h -= 2.0;
                }
                if r.h < 0.4 {
                    continue;
                }
                let shape = if k == shown.len() - 1 {
                    Shape::Bar(r, 4.0)
                } else {
                    Shape::Rect(r)
                };
                let color = series_color(s.slot).opacity(if dim { 0.45 } else { 1.0 });
                ops.push(Op::Fill(shape, color));
            }
        }
        ops
    }

    fn tip(&self, s: Size, p: Point) -> Option<(Point, El)> {
        let g = self.geometry(s);
        let i = g.index(p.x, self.buckets.len())?;
        let b = &self.buckets[i];
        let show = |v| f::value(v, self.metric, &self.dashboard);
        let mut rows: Vec<(&Series, f64)> = self
            .series
            .iter()
            .filter_map(|s| Some((s, *b.values.get(&s.id).filter(|v| **v > 0.0)?)))
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        let rows = rows.into_iter().take(8);
        let rows = rows.map(|(s, v)| (series_color(s.slot), s.name.clone(), show(v)));
        let subtitle = if b.total > 0.0 {
            format!("{} in total", show(b.total))
        } else {
            "No usage".into()
        };
        let x = g.x(i);
        let left = tip_x(x - 12.0, x + 12.0, g.plot.mid_x(), x, s.w - TIP_WIDTH);
        let el = tooltip(
            f::bucket_label(b, self.unit),
            Some(subtitle),
            rows.collect(),
        );
        Some((point(left, 0.0), el))
    }

    fn summary(&self) -> String {
        let show = |v| f::value(v, self.metric, &self.dashboard);
        let total = self.buckets.iter().map(|b| b.total).sum();
        let mut s = format!(
            "{} over time, {} in total",
            self.metric.title(),
            show(total)
        );
        let peak = self
            .buckets
            .iter()
            .max_by(|a, b| a.total.total_cmp(&b.total));
        if let Some(p) = peak.filter(|p| p.total > 0.0) {
            let when = f::bucket_label(p, self.unit);
            s += &format!(", highest {} on {when}", show(p.total));
        }
        s
    }

    pub fn view(self) -> El {
        let me = Rc::new(self);
        let tip = me.clone();
        canvas(me.summary(), 196.0, move |s, p| me.draw(s, p)).tip(move |s, p| tip.tip(s, p))
    }
}

/// Swatch and name for every series; wraps.
pub fn legend(series: &[Series]) -> El {
    let entry = |s: &Series| {
        row(
            6.0,
            Align::Center,
            vec![
                fill(series_color(s.slot), 2.0).frame(9.0, 9.0),
                text(&s.name).font(SMALL).color(SECONDARY).lines(1),
            ],
        )
    };
    flow(14.0, 6.0, series.iter().map(entry).collect())
}

// A year of days

/// One column per week, Monday on top. Cells grow or shrink so the full 53
/// weeks always fit the width.
pub struct Calendar {
    /// By day offset.
    pub values: Vec<f64>,
    pub tokens: Vec<f64>,
    pub costs: Vec<f64>,
    pub dashboard: Rc<Dashboard>,
    pub metric: Metric,
}

const CELL_GAP: f64 = 2.0;
const LEFT: f64 = 28.0;
const TOP: f64 = 15.0;

struct Weeks {
    cell: f64,
    weeks: i64,
    /// Offset of the Monday in the first column.
    first: i64,
    x: f64,
}

fn cell_size(width: f64) -> f64 {
    ((width - LEFT + CELL_GAP) / 53.0 - CELL_GAP).clamp(6.0, 13.0)
}

impl Weeks {
    fn at(&self, p: Point) -> Option<i64> {
        let step = self.cell + CELL_GAP;
        if p.x < self.x || p.y < TOP {
            return None;
        }
        let (col, row) = (((p.x - self.x) / step) as i64, ((p.y - TOP) / step) as i64);
        (col < self.weeks && row < 7).then_some(self.first + col * 7 + row)
    }
}

impl Calendar {
    fn weeks(&self, width: f64) -> Weeks {
        let cell = cell_size(width);
        let step = cell + CELL_GAP;
        let weeks = (((width - LEFT + CELL_GAP) / step) as i64).clamp(4, 53);
        let today = self.dashboard.today_offset();
        let monday = today - cal::weekday(self.dashboard.day(today)) as i64;
        Weeks {
            cell,
            weeks,
            first: monday - (weeks - 1) * 7,
            x: LEFT + (width - LEFT - (weeks as f64 * step - CELL_GAP)).max(0.0),
        }
    }

    fn value(&self, offset: i64) -> f64 {
        let i = usize::try_from(offset).ok();
        i.and_then(|i| self.values.get(i)).copied().unwrap_or(0.0)
    }

    fn hovered(&self, w: &Weeks, p: Option<Point>) -> Option<i64> {
        w.at(p?)
            .filter(|o| (0..=self.dashboard.today_offset()).contains(o))
    }

    fn draw(&self, s: Size, pointer: Option<Point>) -> Vec<Op> {
        let w = self.weeks(s.w);
        let step = w.cell + CELL_GAP;
        let scale = Scale::new((0..w.weeks * 7).map(|i| self.value(w.first + i)));
        let hover = self.hovered(&w, pointer);
        let radius = (w.cell * 0.22).max(1.5);
        let mut ops = Vec::new();
        for row in [0usize, 2, 4] {
            let y = TOP + row as f64 * step + w.cell / 2.0;
            let day = sys::weekday_name(row, true);
            ops.push(Op::Text(
                day,
                TICK,
                SECONDARY,
                point(0.0, y),
                Anchor::Leading,
            ));
        }
        let (mut month, mut labeled) = (None, -100.0);
        for col in 0..w.weeks {
            let x = w.x + col as f64 * step;
            let monday = w.first + col * 7;
            let day = self.dashboard.day(monday);
            let m = cal::civil(day).1;
            if month.is_some_and(|last| last != m) && x - labeled > 26.0 {
                let name = sys::format_day(day, 0, Template::Month);
                ops.push(Op::Text(
                    name,
                    TICK,
                    SECONDARY,
                    point(x, 0.0),
                    Anchor::TopLeading,
                ));
                labeled = x;
            }
            month = Some(m);
            for row in 0..7 {
                let o = monday + row;
                if o > self.dashboard.today_offset() {
                    break;
                }
                let r = rect(x, TOP + row as f64 * step, w.cell, w.cell);
                ops.push(Op::Fill(
                    Shape::Round(r, radius),
                    scale.color(self.value(o)),
                ));
                if hover == Some(o) {
                    ops.push(outline(r, radius + 0.5));
                }
            }
        }
        ops
    }

    fn tip(&self, s: Size, p: Point) -> Option<(Point, El)> {
        let w = self.weeks(s.w);
        let o = self.hovered(&w, Some(p))?;
        let on_day = |v: &[f64]| v.get(o as usize).copied().unwrap_or(0.0);
        let tokens = on_day(&self.tokens);
        let subtitle = if tokens > 0.0 {
            let cost = f::money(&self.dashboard, on_day(&self.costs));
            format!("{} tokens · {cost}", f::tokens(tokens as i64))
        } else {
            "No usage".into()
        };
        let x = w.x + ((o - w.first) / 7) as f64 * (w.cell + CELL_GAP);
        let left = tip_x(x - 10.0, x + w.cell + 10.0, s.w / 2.0, x, f64::INFINITY);
        let el = tooltip(f::day_long(self.dashboard.day(o)), Some(subtitle), vec![]);
        Some((point(left, 4.0), el))
    }

    pub fn view(self) -> El {
        let label = format!(
            "Daily {} for the last year",
            self.metric.title().to_lowercase()
        );
        let me = Rc::new(self);
        let tip = me.clone();
        canvas(label, 0.0, move |s, p| me.draw(s, p))
            .tip(move |s, p| tip.tip(s, p))
            .canvas_height(|w| (TOP + 7.0 * (cell_size(w) + CELL_GAP)).round())
    }
}

fn outline(r: Rect, radius: f64) -> Op {
    Op::Stroke(
        Shape::Round(r.outset(1.0), radius),
        PRIMARY.opacity(0.7),
        1.0,
    )
}

pub fn heat_legend() -> El {
    let word = |s: &str| text(s).font(TICK).color(SECONDARY);
    let swatch = |c: Color| fill(c, 2.5).frame(10.0, 10.0);
    let mut parts = vec![word("Less"), swatch(EMPTY)];
    parts.extend(HEAT.map(swatch));
    parts.push(word("More"));
    row(3.0, Align::Center, parts)
}

// Hour and weekday

pub struct Hours {
    /// Monday first, 24 hours each.
    pub grid: [[f64; 24]; 7],
    pub metric: Metric,
    pub dashboard: Rc<Dashboard>,
}

const HOUR_ROW: f64 = 13.0;

fn hour_width(width: f64) -> f64 {
    ((width - LEFT - CELL_GAP * 23.0) / 24.0).max(4.0)
}

impl Hours {
    fn at(&self, s: Size, p: Point) -> Option<(usize, usize)> {
        let step = hour_width(s.w) + CELL_GAP;
        if p.x < LEFT || p.y < 0.0 {
            return None;
        }
        let (row, hour) = (
            (p.y / (HOUR_ROW + CELL_GAP)) as usize,
            ((p.x - LEFT) / step) as usize,
        );
        (row < 7 && hour < 24).then_some((row, hour))
    }

    fn draw(&self, s: Size, pointer: Option<Point>) -> Vec<Op> {
        let w = hour_width(s.w);
        let scale = Scale::new(self.grid.iter().flatten().copied());
        let hover = pointer.and_then(|p| self.at(s, p));
        let mut ops = Vec::new();
        for (row, hours) in self.grid.iter().enumerate() {
            let y = row as f64 * (HOUR_ROW + CELL_GAP);
            if row % 2 == 0 {
                let at = point(0.0, y + HOUR_ROW / 2.0);
                ops.push(Op::Text(
                    sys::weekday_name(row, true),
                    TICK,
                    SECONDARY,
                    at,
                    Anchor::Leading,
                ));
            }
            for (h, v) in hours.iter().enumerate() {
                let r = rect(LEFT + h as f64 * (w + CELL_GAP), y, w, HOUR_ROW);
                ops.push(Op::Fill(Shape::Round(r, 2.5), scale.color(*v)));
                if hover == Some((row, h)) {
                    ops.push(outline(r, 3.0));
                }
            }
        }
        for h in [0, 6, 12, 18] {
            let x = LEFT + h as f64 * (w + CELL_GAP);
            let at = point(x, 7.0 * (HOUR_ROW + CELL_GAP) + 2.0);
            ops.push(Op::Text(
                format!("{h:02}:00"),
                TICK.digits(),
                SECONDARY,
                at,
                Anchor::TopLeading,
            ));
        }
        ops
    }

    fn tip(&self, s: Size, p: Point) -> Option<(Point, El)> {
        let (row, h) = self.at(s, p)?;
        let v = self.grid[row][h];
        let title = format!(
            "{} {h:02}:00–{:02}:00",
            sys::weekday_name(row, false),
            (h + 1) % 24
        );
        let subtitle = if v > 0.0 {
            format!(
                "{} in this range",
                f::value(v, self.metric, &self.dashboard)
            )
        } else {
            "No usage".into()
        };
        let w = hour_width(s.w);
        let x = LEFT + h as f64 * (w + CELL_GAP);
        let left = tip_x(x - 8.0, x + w + 8.0, s.w / 2.0, x, f64::INFINITY);
        let step = HOUR_ROW + CELL_GAP;
        let top = (row as f64 * step).min(7.0 * step - 40.0);
        Some((point(left, top), tooltip(title, Some(subtitle), vec![])))
    }

    pub fn view(self) -> El {
        let label = match busiest_hour(&self.grid) {
            Some((day, hour)) => {
                format!(
                    "Busiest hour: {} at {hour}:00",
                    sys::weekday_name(day, false)
                )
            }
            None => "No usage by hour yet".into(),
        };
        let me = Rc::new(self);
        let tip = me.clone();
        let height = 7.0 * (HOUR_ROW + CELL_GAP) + 14.0;
        canvas(label, height, move |s, p| me.draw(s, p)).tip(move |s, p| tip.tip(s, p))
    }
}

// Small figures

pub fn sparkline(values: Vec<f64>) -> El {
    canvas("", 34.0, move |s, _| {
        let base = Shape::Line(vec![point(0.0, s.h - 0.5), point(s.w, s.h - 0.5)]);
        let mut ops = vec![Op::Stroke(base, GRID, 1.0)];
        let max = values.iter().copied().fold(0.0, f64::max);
        if values.len() < 2 || max <= 0.0 {
            return ops;
        }
        let step = s.w / (values.len() - 1) as f64;
        let y = |v: f64| s.h - 1.5 - v / max * (s.h - 4.0);
        let line: Vec<Point> = values
            .iter()
            .enumerate()
            .map(|(i, v)| point(i as f64 * step, y(*v)))
            .collect();
        let mut area = line.clone();
        area.extend([point(s.w, s.h), point(0.0, s.h)]);
        ops.push(Op::Fill(Shape::Area(area), SLOTS[0].opacity(0.12)));
        ops.push(Op::Stroke(Shape::Line(line), SLOTS[0], 2.0));
        ops
    })
}

/// One whole split into parts; the rows beside it carry the figures.
pub fn split_bar(parts: Vec<(f64, Color)>) -> El {
    canvas("", 8.0, move |s, _| {
        let shown: Vec<_> = parts.iter().filter(|p| p.0 > 0.0).collect();
        let total: f64 = shown.iter().map(|p| p.0).sum();
        let room = s.w - 2.0 * shown.len().saturating_sub(1) as f64;
        let mut x = 0.0;
        let bar = |(v, c): &&(f64, Color)| {
            let w = (room * v / total).max(3.0);
            let r = rect(x, 0.0, w, s.h);
            x += w + 2.0;
            Op::Fill(Shape::Round(r, (s.h / 2.0).min(w / 2.0)), *c)
        };
        shown.iter().map(bar).collect()
    })
}

/// Every bucket's biggest parts, for the table.
pub fn biggest(b: &Bucket, series: &[Series], metric: Metric, d: &Dashboard) -> String {
    let mut v: Vec<(&SeriesId, &f64)> = b.values.iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(a.1));
    v.into_iter()
        .take(3)
        .filter_map(|(id, v)| {
            let s = series.iter().find(|s| s.id == *id)?;
            Some(format!("{} {}", s.name, f::value(*v, metric, d)))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_steps_are_round() {
        assert_eq!(nice_step(0.0, 3), 1.0);
        assert_eq!(nice_step(10.0, 3), 5.0);
        assert_eq!(nice_step(7.0, 3), 2.5);
        assert_eq!(nice_step(290.0, 3), 100.0);
        assert_eq!(nice_step(28.0, 3), 10.0);
    }

    #[test]
    fn heat_follows_quantiles() {
        let s = Scale::new((0..=100).map(f64::from));
        assert_eq!(s.color(0.0), EMPTY);
        assert_eq!(s.color(1.0), HEAT[0]);
        assert_eq!(s.color(100.0), HEAT[4]);
    }

    #[test]
    fn a_year_fits() {
        assert_eq!(cell_size(602.0), (576.0 / 53.0) - 2.0);
        assert_eq!(cell_size(2000.0), 13.0);
        assert_eq!(cell_size(100.0), 6.0);
    }
}
