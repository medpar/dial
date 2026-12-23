//! Colors, type and geometry, independent of AppKit.

/// A color that knows its light and dark forms.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Color {
    pub base: Base,
    pub alpha: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Base {
    Primary,
    Secondary,
    Tertiary,
    /// The same grays where macOS can't blend them with a blurred window.
    SecondaryMix,
    TertiaryMix,
    /// The symbol of a menu.
    Menu,
    Accent,
    Link,
    TextBackground,
    WindowBackground,
    Caution,
    Limit,
    Orange,
    Red,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    /// 0xRRGGBBAA in light and dark mode.
    Pair(u32, u32),
}

const fn base(base: Base) -> Color {
    Color { base, alpha: 1.0 }
}

pub const PRIMARY: Color = base(Base::Primary);
pub const SECONDARY: Color = base(Base::Secondary);
pub const TERTIARY: Color = base(Base::Tertiary);
pub const MENU: Color = base(Base::Menu);
/// Words on something that blurs what is behind it.
pub const GLASS_PRIMARY: Color = rgb(0x464646, 0xe9e9e9);
pub const GLASS_SECONDARY: Color = rgb(0x7f7f7f, 0x7c7c7c);
pub const ACCENT: Color = base(Base::Accent);
pub const LINK: Color = base(Base::Link);
pub const WINDOW_BACKGROUND: Color = base(Base::WindowBackground);
pub const TEXT_BACKGROUND: Color = base(Base::TextBackground);
pub const GREEN: Color = base(Base::Green);
pub const CLEAR: Color = rgb(0, 0);
pub const WHITE: Color = rgb(0xffffff, 0xffffff);
pub const BLACK: Color = rgb(0, 0);

/// Close to a limit, and at it.
pub const CAUTION: Color = base(Base::Caution);
pub const LIMIT: Color = base(Base::Limit);

/// 0xRRGGBB in light and dark mode.
pub const fn rgb(light: u32, dark: u32) -> Color {
    base(Base::Pair(light << 8 | 0xff, dark << 8 | 0xff))
}

/// 0xRRGGBBAA in light and dark mode.
pub const fn rgba(light: u32, dark: u32) -> Color {
    base(Base::Pair(light, dark))
}

impl Color {
    /// The color to use next to others in one text, and in what is faded as a
    /// whole. macOS blends its grays only when they stand alone.
    pub fn mix(self) -> Color {
        let base = match self.base {
            Base::Secondary if self.alpha == 1.0 => Base::SecondaryMix,
            Base::Tertiary if self.alpha == 1.0 => Base::TertiaryMix,
            b => b,
        };
        Color { base, ..self }
    }

    pub const fn opacity(self, a: f64) -> Color {
        Color {
            base: self.base,
            alpha: self.alpha * a,
        }
    }
}

/// User-assigned account colors (Finder-style tags).
pub const TAGS: [&str; 9] = [
    "", "blue", "teal", "green", "yellow", "orange", "red", "pink", "purple",
];

pub fn tag_color(name: Option<&str>) -> Option<Color> {
    Some(base(match name?.to_lowercase().as_str() {
        "red" => Base::Red,
        "orange" => Base::Orange,
        "yellow" => Base::Yellow,
        "green" => Base::Green,
        "teal" => Base::Teal,
        "blue" => Base::Blue,
        "purple" => Base::Purple,
        "pink" => Base::Pink,
        _ => return None,
    }))
}

/// Color only ever encodes state: neutral ink until a limit gets close.
pub fn level(pct: f64) -> Color {
    if pct >= 90.0 {
        LIMIT
    } else if pct >= 75.0 {
        CAUTION
    } else {
        PRIMARY
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Design {
    Default,
    Rounded,
    Mono,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Font {
    pub size: f64,
    pub weight: Weight,
    pub design: Design,
    /// Digits of equal width, for numbers that change in place.
    pub digits: bool,
}

pub const fn font(size: f64, weight: Weight) -> Font {
    Font {
        size,
        weight,
        design: Design::Default,
        digits: false,
    }
}

/// Type scale: one display size for headers, then body and small. Everything
/// else is told apart by weight and color.
pub const DISPLAY: Font = font(20.0, Weight::Semibold);
pub const BODY: Font = font(13.0, Weight::Regular);
pub const BODY_STRONG: Font = font(13.0, Weight::Semibold);
pub const SMALL: Font = font(11.0, Weight::Regular);
pub const SMALL_STRONG: Font = font(11.0, Weight::Medium);

impl Font {
    pub const fn digits(self) -> Font {
        Font {
            digits: true,
            ..self
        }
    }

    pub const fn weight(self, weight: Weight) -> Font {
        Font { weight, ..self }
    }

    pub const fn design(self, design: Design) -> Font {
        Font { design, ..self }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

pub const fn size(w: f64, h: f64) -> Size {
    Size { w, h }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub const fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub const fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn max_x(&self) -> f64 {
        self.x + self.w
    }

    pub fn max_y(&self) -> f64 {
        self.y + self.h
    }

    pub fn mid_x(&self) -> f64 {
        self.x + self.w / 2.0
    }

    pub fn outset(&self, d: f64) -> Rect {
        rect(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
}

/// Shapes a canvas is drawn with; y grows downwards.
#[derive(Clone, PartialEq, Debug)]
pub enum Shape {
    Rect(Rect),
    Round(Rect, f64),
    /// Rounded at the top, square at the base.
    Bar(Rect, f64),
    Line(Vec<Point>),
    Area(Vec<Point>),
}

/// Which point of a text sits on its anchor.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Anchor {
    TopLeading,
    Top,
    Leading,
    Trailing,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Op {
    Fill(Shape, Color),
    Stroke(Shape, Color, f64),
    Text(String, Font, Color, Point, Anchor),
}
