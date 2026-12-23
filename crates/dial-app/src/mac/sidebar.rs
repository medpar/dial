//! The window's source list.

use super::menu::{Filler, Top};
use super::paint;
use super::views::{plain_label, BoxView, Glyph};
use crate::store::Section;
use crate::ui::el::{Act, Look, Symbol};
use crate::ui::style::*;
use crate::ui::window::{Glyph as Icon, Goes, SideGroup, SideRow, Window};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, PartialEq)]
enum Line {
    Header(&'static str),
    /// Sets apart a group that has no title.
    Gap,
    Row(SideRow),
}

impl Line {
    fn section(&self) -> Option<&Section> {
        match self {
            Line::Row(SideRow {
                goes: Goes::To(s), ..
            }) => Some(s),
            _ => None,
        }
    }

    /// Whether both can be shown by the same row, one after the other.
    fn same_place(&self, o: &Line) -> bool {
        match (self, o) {
            (Line::Row(a), Line::Row(b)) => a.goes == b.goes,
            _ => self == o,
        }
    }
}

pub struct Sidebar {
    pub view: Retained<NSScrollView>,
    table: Retained<Table>,
    list: Retained<List>,
    _menu: Retained<Filler>,
}

impl Sidebar {
    pub fn new(window: &Rc<Window>, mtm: MainThreadMarker) -> Sidebar {
        let list = List::new(window, mtm);
        let table = Table::new(window, mtm);
        let column = NSTableColumn::initWithIdentifier(
            NSTableColumn::alloc(mtm),
            &NSString::from_str("main"),
        );
        column.setResizingMask(NSTableColumnResizingOptions::AutoresizingMask);
        table.addTableColumn(&column);
        table.setHeaderView(None);
        table.setStyle(NSTableViewStyle::SourceList);
        table.setRowSizeStyle(NSTableViewRowSizeStyle::Default);
        table.setFloatsGroupRows(false);
        table.setAllowsEmptySelection(true);
        table.setAllowsMultipleSelection(false);
        table.setIntercellSpacing(NSSize::ZERO);
        table.setBackgroundColor(&NSColor::clearColor());
        table.setColumnAutoresizingStyle(
            NSTableViewColumnAutoresizingStyle::UniformColumnAutoresizingStyle,
        );
        unsafe {
            table.setDataSource(Some(ProtocolObject::from_ref(&*list)));
            table.setDelegate(Some(ProtocolObject::from_ref(&*list)));
            table.setTarget(Some(&list));
            table.setAction(Some(objc2::sel!(clicked:)));
        }

        let menu = NSMenu::new(mtm);
        let filler = Filler::new(Top::Nothing, mtm);
        let (t, l, w) = (table.clone(), list.clone(), window.clone());
        filler.set(Rc::new(move || {
            let line = l.line(t.clickedRow());
            line.and_then(|l| l.section().map(|s| w.sidebar_menu(s)))
                .unwrap_or_default()
        }));
        filler.attach(&menu);
        unsafe { table.setMenu(Some(&menu)) };

        let view = NSScrollView::new(mtm);
        view.setDrawsBackground(false);
        view.setHasVerticalScroller(true);
        view.setAutohidesScrollers(true);
        view.setScrollerStyle(NSScrollerStyle::Overlay);
        view.setDocumentView(Some(&table));
        Sidebar {
            view,
            table,
            list,
            _menu: filler,
        }
    }

    pub fn show(&self, groups: Vec<SideGroup>, selected: Option<Section>) {
        let mut lines = Vec::new();
        for g in groups {
            lines.push(g.title.map_or(Line::Gap, Line::Header));
            lines.extend(g.rows.into_iter().map(Line::Row));
        }
        let s = self.list.ivars();
        let old = s.lines.replace(lines.clone());
        s.quiet.set(true);
        let same = old.len() == lines.len() && old.iter().zip(&lines).all(|(a, b)| a.same_place(b));
        if same {
            for (i, (a, b)) in old.iter().zip(&lines).enumerate() {
                if let Line::Row(row) = b {
                    if a != b {
                        self.refresh(i as isize, row);
                    }
                }
            }
        } else {
            self.table.reloadData();
        }
        let at = lines
            .iter()
            .position(|l| selected.is_some() && l.section() == selected.as_ref());
        let now = self.table.selectedRow();
        match at {
            Some(i) if now != i as isize => {
                self.table.selectRowIndexes_byExtendingSelection(
                    &NSIndexSet::indexSetWithIndex(i),
                    false,
                );
                self.table.scrollRowToVisible(i as isize);
            }
            None if now >= 0 => unsafe { self.table.deselectAll(None) },
            _ => {}
        }
        s.quiet.set(false);
    }

    fn refresh(&self, row: isize, line: &SideRow) {
        let cell = self.table.viewAtColumn_row_makeIfNecessary(0, row, false);
        if let Some(c) = cell.and_then(|c| c.downcast::<SideCell>().ok()) {
            c.set(line);
        }
    }

    /// Some titles are paler while the window is in the back.
    pub fn retint(&self) {
        for i in 0..self.table.numberOfRows() {
            let cell = self.table.viewAtColumn_row_makeIfNecessary(0, i, false);
            if let Some(c) = cell.and_then(|c| c.downcast::<SideCell>().ok()) {
                c.tint();
            }
        }
    }

    pub fn focus(&self, w: &NSWindow) {
        w.makeFirstResponder(Some(&self.table));
    }
}

pub struct ListState {
    window: Rc<Window>,
    lines: RefCell<Vec<Line>>,
    /// The selection is being set from the outside.
    quiet: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialSidebarList"]
    #[ivars = ListState]
    struct List;

    unsafe impl NSObjectProtocol for List {}
    unsafe impl NSControlTextEditingDelegate for List {}

    unsafe impl NSTableViewDataSource for List {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn count(&self, _t: &NSTableView) -> isize {
            self.ivars().lines.borrow().len() as isize
        }
    }

    unsafe impl NSTableViewDelegate for List {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn cell(
            &self,
            _t: &NSTableView,
            _c: Option<&NSTableColumn>,
            row: isize,
        ) -> Option<Retained<NSView>> {
            self.line(row).map(|l| make(l, self.mtm()))
        }

        #[unsafe(method(tableView:heightOfRow:))]
        fn height(&self, t: &NSTableView, row: isize) -> f64 {
            let row_height = t.rowHeight();
            match self.line(row) {
                // The first title sits right below the toolbar.
                Some(Line::Header(_)) if row == 0 => HEADER,
                Some(Line::Header(_)) => HEADER + GAP,
                Some(Line::Gap) => GAP,
                _ => row_height,
            }
        }

        #[unsafe(method_id(tableView:rowViewForRow:))]
        fn row_view(&self, _t: &NSTableView, _row: isize) -> Option<Retained<NSTableRowView>> {
            Some(Retained::into_super(Band::new(self.mtm())))
        }

        #[unsafe(method_id(tableView:typeSelectStringForTableColumn:row:))]
        fn typed(
            &self,
            _t: &NSTableView,
            _c: Option<&NSTableColumn>,
            row: isize,
        ) -> Option<Retained<NSString>> {
            self.line(row).and_then(|l| match l {
                Line::Row(r) => Some(NSString::from_str(&r.title)),
                _ => None,
            })
        }

        #[unsafe(method(tableView:shouldSelectRow:))]
        fn selectable(&self, _t: &NSTableView, row: isize) -> bool {
            self.line(row).is_some_and(|l| l.section().is_some())
        }

        #[unsafe(method(tableViewSelectionDidChange:))]
        fn selected(&self, note: &NSNotification) {
            if self.ivars().quiet.get() {
                return;
            }
            let table = note.object().and_then(|o| o.downcast::<NSTableView>().ok());
            let line = table.and_then(|t| self.line(t.selectedRow()));
            if let Some(s) = line.as_ref().and_then(Line::section) {
                self.ivars().window.store.set_section(s.clone());
            }
        }
    }

    impl List {
        #[unsafe(method(clicked:))]
        fn clicked(&self, t: &NSTableView) {
            if let Some(Line::Row(SideRow {
                goes: Goes::Add(kind),
                ..
            })) = self.line(t.clickedRow())
            {
                self.ivars().window.add_account(kind);
            }
        }
    }
);

const HEADER: f64 = 19.0;
const GAP: f64 = 13.0;

impl List {
    fn new(window: &Rc<Window>, mtm: MainThreadMarker) -> Retained<List> {
        let this = List::alloc(mtm).set_ivars(ListState {
            window: window.clone(),
            lines: RefCell::default(),
            quiet: Cell::default(),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn line(&self, row: isize) -> Option<Line> {
        let i = usize::try_from(row).ok()?;
        self.ivars().lines.borrow().get(i).cloned()
    }
}

fn make(line: Line, mtm: MainThreadMarker) -> Retained<NSView> {
    match line {
        Line::Gap => NSView::new(mtm),
        Line::Header(title) => header(title, mtm),
        Line::Row(r) => {
            let c = SideCell::new(mtm);
            c.set(&r);
            Retained::into_super(Retained::into_super(c))
        }
    }
}

fn header(title: &str, mtm: MainThreadMarker) -> Retained<NSView> {
    let v = HeaderCell::new(mtm);
    let label = plain_label(mtm);
    let style = font(11.0, Weight::Semibold);
    label.setAttributedStringValue(&paint::styled(title, style, HEADING));
    label.sizeToFit();
    v.addSubview(&label);
    Retained::into_super(v)
}

/// Moves `v` to `x`, counted from the edge of the row, and to `y`.
fn put(cell: &NSView, v: &NSView, x: f64, y: f64) {
    v.setFrameOrigin(NSPoint::new(x - cell.frame().origin.x, y));
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialSideHeader"]
    struct HeaderCell;

    impl HeaderCell {
        #[unsafe(method(layout))]
        fn lay_out(&self) {
            unsafe {
                let _: () = msg_send![super(self), layout];
            }
            if let Some(l) = self.subviews().firstObject() {
                // On the bottom of the row, whatever its height.
                put(self, &l, 12.0, (HEADER - l.frame().size.height) / 2.0);
            }
        }
    }
);

impl HeaderCell {
    fn new(mtm: MainThreadMarker) -> Retained<HeaderCell> {
        unsafe { msg_send![HeaderCell::alloc(mtm), init] }
    }
}

define_class!(
    /// Paints the selection the way SwiftUI's lists do.
    #[unsafe(super(NSTableRowView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialSideBand"]
    struct Band;

    impl Band {
        #[unsafe(method(drawSelectionInRect:))]
        fn draw(&self, _dirty: NSRect) {
            let color = if self.isEmphasized() {
                NSColor::selectedContentBackgroundColor()
            } else {
                NSColor::unemphasizedSelectedContentBackgroundColor()
            };
            color.setFill();
            let r = NSInsetRect(self.bounds(), 10.0, 0.0);
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0).fill();
        }

        #[unsafe(method(interiorBackgroundStyle))]
        fn style(&self) -> NSBackgroundStyle {
            if self.isSelected() && self.isEmphasized() {
                NSBackgroundStyle::Emphasized
            } else {
                NSBackgroundStyle::Normal
            }
        }
    }
);

impl Band {
    fn new(mtm: MainThreadMarker) -> Retained<Band> {
        unsafe { msg_send![Band::alloc(mtm), init] }
    }
}

struct Parts {
    /// The colors of the symbol and the text while the row isn't selected.
    ink: Cell<(Color, Color)>,
    wide: Cell<f64>,
    icon: Retained<Glyph>,
    busy: Retained<NSProgressIndicator>,
    label: Retained<NSTextField>,
    tag: Retained<BoxView>,
    alert: Retained<BoxView>,
}

define_class!(
    #[unsafe(super(NSTableCellView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialSideCell"]
    #[ivars = Parts]
    struct SideCell;

    impl SideCell {
        #[unsafe(method(layout))]
        fn lay_out(&self) {
            unsafe {
                let _: () = msg_send![super(self), layout];
            }
            self.arrange();
        }

        #[unsafe(method(setBackgroundStyle:))]
        fn restyle(&self, s: NSBackgroundStyle) {
            unsafe {
                let _: () = msg_send![super(self), setBackgroundStyle: s];
            }
            self.tint();
        }
    }
);

impl SideCell {
    fn new(mtm: MainThreadMarker) -> Retained<SideCell> {
        let busy = NSProgressIndicator::new(mtm);
        busy.setStyle(NSProgressIndicatorStyle::Spinning);
        busy.setControlSize(NSControlSize::Small);
        let this = SideCell::alloc(mtm).set_ivars(Parts {
            ink: Cell::new((PRIMARY, PRIMARY)),
            wide: Cell::default(),
            icon: Glyph::new(mtm),
            busy,
            label: plain_label(mtm),
            tag: BoxView::new(mtm),
            alert: BoxView::new(mtm),
        });
        let v: Retained<SideCell> = unsafe { msg_send![super(this), init] };
        let p = v.ivars();
        for part in [&**p.icon, &p.busy, &p.label, &p.tag, &p.alert] as [&NSView; 5] {
            v.addSubview(part);
        }
        v
    }

    /// Text and plain symbols turn white on the selection.
    fn tint(&self) {
        let p = self.ivars();
        let lit = self.backgroundStyle() == NSBackgroundStyle::Emphasized;
        let (icon, text) = p.ink.get();
        let plain = icon == PRIMARY;
        let back = self.window().is_some_and(|w| !w.isKeyWindow());
        let icon = match icon {
            PRIMARY if lit => WHITE,
            PRIMARY if back => BACK_ICON,
            c => deep_icon(c),
        };
        let text = match text {
            _ if lit => WHITE,
            PRIMARY if plain && back => HEADING,
            c => deep(c),
        };
        // AppKit would turn every symbol white on the selection.
        if let Some(c) = p.icon.cell() {
            c.setBackgroundStyle(NSBackgroundStyle::Normal);
        }
        p.icon.setContentTintColor(Some(&paint::color(icon)));
        p.label.setTextColor(Some(&paint::color(text)));
    }

    fn set(&self, r: &SideRow) {
        let p = self.ivars();
        let busy = r.glyph == Icon::Busy;
        p.icon.setHidden(busy);
        p.busy.setHidden(!busy);
        let mut icon = PRIMARY;
        if let Icon::Symbol(name, color) = &r.glyph {
            icon = *color;
            p.icon.set(&Symbol {
                name: name.to_string(),
                // Pages have smaller symbols than accounts.
                size: if *color == PRIMARY { 13.0 } else { 14.0 },
                weight: Weight::Regular,
                color: *color,
                spin: false,
            });
            unsafe { p.busy.stopAnimation(None) };
        } else {
            unsafe { p.busy.startAnimation(None) };
        }
        p.label.setStringValue(&NSString::from_str(&r.title));
        p.label.setFont(Some(&paint::font(BODY)));
        p.wide
            .set(paint::styled(&r.title, BODY, PRIMARY).size().width);
        p.ink
            .set((icon, if r.dimmed { SECONDARY } else { PRIMARY }));
        self.tint();
        p.label.setMaximumNumberOfLines(1);
        p.label
            .setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        for (v, color) in [(&p.tag, r.tag), (&p.alert, r.alert.then_some(CAUTION))] {
            v.setHidden(color.is_none());
            let look = Look {
                fill: color,
                radius: f64::INFINITY,
                ..Look::default()
            };
            v.set(&look, &Act::default());
            v.setFrameSize(NSSize::new(DOT, DOT));
        }
        let help = (!r.help.is_empty()).then(|| NSString::from_str(r.help));
        self.setToolTip(help.as_deref());
        self.setNeedsLayout(true);
    }

    fn arrange(&self) {
        let p = self.ivars();
        let row = unsafe { self.superview() }
            .map_or(self.frame(), |v| v.frame())
            .size;
        let middle = |h: f64| (self.frame().size.height - h).round() / 2.0;
        let icon = p.icon.image().map_or(NSSize::new(16.0, 16.0), |i| i.size());
        p.icon.setFrameSize(icon);
        let page = p.ink.get().0 == PRIMARY;
        put(
            self,
            &p.icon,
            (2.0 * ICON - icon.width).round() / 2.0,
            middle(icon.height) - if page { 0.5 } else { 0.0 },
        );
        p.busy.setFrameSize(NSSize::new(16.0, 16.0));
        put(self, &p.busy, ICON - 8.0, middle(16.0));

        let alert = if p.alert.isHidden() { 0.0 } else { DOT + 4.0 };
        let tag = if p.tag.isHidden() { 0.0 } else { DOT + 6.0 };
        let room = (row.width - EDGE - alert - TEXT - tag).max(0.0);
        let high = p.label.intrinsicContentSize().height;
        let wide = p.wide.get().min(room);
        let pad = paint::TEXT_PADDING;
        p.label.setFrameSize(NSSize::new(wide + 2.0 * pad, high));
        put(self, &p.label, TEXT - pad, middle(high));
        put(self, &p.tag, TEXT + wide + 6.0, middle(DOT));
        put(self, &p.alert, row.width - EDGE - DOT, middle(DOT));
    }
}

/// Inks as SwiftUI blends them with the sidebar.
fn deep(c: Color) -> Color {
    match c {
        PRIMARY => rgb(0x4a4a4a, 0xebebeb),
        SECONDARY => rgb(0x757575, 0xb4b4b4),
        TERTIARY => HEADING,
        c => c,
    }
}

fn deep_icon(c: Color) -> Color {
    match c {
        PRIMARY => PLAIN_ICON,
        TERTIARY if !paint::since_26() => HEADING,
        SECONDARY | TERTIARY => PALE_ICON,
        c => c,
    }
}

const HEADING: Color = rgb(0xb6b6b6, 0x797979);
const PLAIN_ICON: Color = rgb(0x0a7aff, 0x1a94ff);
const BACK_ICON: Color = rgb(0xa7c8f0, 0x1b4068);
const PALE_ICON: Color = rgb(0x757575, 0x9e9e9f);

/// From the edge of a row: the middle of its icon, its text, its far end.
const ICON: f64 = 26.0;
const TEXT: f64 = 40.0;
const EDGE: f64 = 16.0;
const DOT: f64 = 7.0;

define_class!(
    #[unsafe(super(NSTableView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DialSidebarTable"]
    #[ivars = Rc<Window>]
    struct Table;

    impl Table {
        #[unsafe(method(keyDown:))]
        fn key(&self, e: &NSEvent) {
            match e.keyCode() {
                51 | 117 => self.ivars().remove_selected(),
                _ => unsafe { msg_send![super(self), keyDown: e] },
            }
        }
    }
);

impl Table {
    fn new(window: &Rc<Window>, mtm: MainThreadMarker) -> Retained<Table> {
        let this = Table::alloc(mtm).set_ivars(window.clone());
        unsafe { msg_send![super(this), init] }
    }
}
