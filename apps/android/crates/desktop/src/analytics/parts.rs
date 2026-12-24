//! What the reports are drawn with: tiles, tables and bars (apps/web/src/components/settings/chart.tsx).

use huntaway_client::logic::time::Day;
use rune::tok::TextStyle;
use rune::{Color, El, col, el, row, spacer, text};

use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

const CELL: TextStyle = TextStyle::new(12.5, 400.0);

pub fn swatch(color: u32) -> El {
    swatch_of(Color::srgb(color))
}

pub fn swatch_of(color: Color) -> El {
    el().size(10.0, 10.0).radius(3.0).fill(color).a11y_hidden()
}

/// A lighter ground than the page's.
pub fn ground() -> Color {
    theme::panel().alpha(0.6)
}

pub fn title(said: &str) -> El {
    text(said.to_owned()).role("heading").font(TextStyle::new(13.0, 500.0)).color(theme::fg())
}

pub fn section(key: &str, head: El, body: impl IntoIterator<Item = El>) -> El {
    col().key(key.to_owned()).w_full().gap(8.0).child(head).children(body)
}

pub fn empty(said: &str) -> El {
    let words = text(said.to_owned()).font(CELL).color(theme::faint());
    row().w_full().center().py(24.0).radius(8.0).border(1.0, theme::line()).child(words)
}

pub fn boxed(body: impl IntoIterator<Item = El>) -> El {
    col().w_full().radius(8.0).border(1.0, theme::line()).fill(ground()).children(body)
}

pub struct Tile {
    pub label: &'static str,
    pub value: String,
    pub hint: String,
    pub help: &'static str,
    /// It is the one to look at first.
    pub hero: bool,
}

pub fn tile(label: &'static str, value: impl Into<String>, hint: impl Into<String>) -> Tile {
    Tile { label, value: value.into(), hint: hint.into(), help: "", hero: false }
}

impl Tile {
    fn view(self) -> El {
        let small = |said: String| text(said).font(TextStyle::new(11.5, 400.0).lh(16.0)).color(theme::faint());
        let size = if self.hero { 26.0 } else { 20.0 };
        let card = col()
            .key(format!("tile/{}", self.label))
            .role("group")
            .label(format!("{}: {}", self.label, self.value))
            .w(0.0)
            .grow(1.0)
            .px(16.0)
            .py(12.0)
            .gap(3.0)
            .radius(8.0)
            .border(1.0, theme::line())
            .fill(ground())
            .child(small(self.label.to_owned()))
            .child(text(self.value).font(TextStyle::new(size, 600.0).lh(32.0)).color(theme::fg()))
            .child(small(self.hint).w_full().wrap());
        if self.help.is_empty() { card } else { card.help(self.help) }
    }
}

/// So many tiles in a row, or half as many where it is narrow.
pub fn tiles(all: Vec<Tile>, width: f32) -> El {
    let per = if width < 640.0 { all.len().div_ceil(2) } else { all.len() }.max(1);
    let mut lines = Vec::new();
    let mut all = all.into_iter().peekable();
    while all.peek().is_some() {
        lines.push(row().w_full().items_stretch().gap(12.0).children(all.by_ref().take(per).map(Tile::view)));
    }
    col().key("tiles").w_full().gap(12.0).children(lines)
}

#[derive(Clone, Copy)]
pub struct Column {
    pub title: &'static str,
    /// None takes what the others leave.
    pub width: Option<f32>,
    pub right: bool,
    pub help: &'static str,
}

pub fn wide(title: &'static str) -> Column {
    Column { title, width: None, right: false, help: "" }
}

pub fn left(title: &'static str, width: f32) -> Column {
    Column { title, width: Some(width), right: false, help: "" }
}

pub fn right(title: &'static str, width: f32) -> Column {
    Column { title, width: Some(width), right: true, help: "" }
}

impl Column {
    pub fn help(self, help: &'static str) -> Self {
        Self { help, ..self }
    }
}

/// What a cell without a width of its own is at least.
const WIDE: f32 = 260.0;

/// A table as wide as it is given, or wider and scrolled where its columns need it.
pub struct Table {
    key: String,
    columns: Vec<Column>,
    rows: Vec<El>,
    foot: Option<El>,
}

impl Table {
    pub fn new(key: &str, columns: Vec<Column>) -> Self {
        Self { key: key.to_owned(), columns, rows: Vec::new(), foot: None }
    }

    /// A line of the table, with its cells laid in its columns.
    pub fn line(&self, key: String, cells: Vec<El>) -> El {
        let cells = self.columns.iter().zip(cells).map(|(c, cell)| {
            let of = row().h_full().px(12.0).gap(6.0).items_center();
            let of = if let Some(w) = c.width { of.w(w) } else { of.w(0.0).grow(1.0) };
            if c.right { of.child(spacer()).child(cell) } else { of.child(cell) }
        });
        row().key(key).w_full().h(30.0).items_center().fill(ground()).children(cells)
    }

    pub fn push(&mut self, line: El) {
        self.rows.push(line);
    }

    /// A button below it, for the rows that aren't there yet.
    pub fn more(&mut self, key: &'static str, shown: usize, all: usize) {
        self.foot = (all > shown).then(|| more(key, all));
    }

    pub fn view(self, width: f32) -> El {
        let least: f32 = self.columns.iter().map(|c| c.width.unwrap_or(WIDE)).sum();
        let heads = self.columns.iter().map(|c| {
            let said = text(c.title).font(TextStyle::new(11.5, 400.0)).color(theme::faint());
            if c.help.is_empty() { said } else { said.help(c.help) }
        });
        let head = self.line("head".into(), heads.collect()).h(32.0).fill(theme::panel());
        let rows = self.rows.into_iter().flat_map(|line| [ui::line(), line]);
        let body = col().w(width.max(least) - 2.0).child(head).children(rows).children(self.foot);
        let frame = col().key(self.key).role("table").w_full().radius(8.0).border(1.0, theme::line()).clip_rounded(8.0);
        if least > width { frame.child(row().key("scroll").w_full().scroll_x().child(body)) } else { frame.child(body) }
    }
}

/// Shows all of a list, once it is asked for.
pub fn more(key: &'static str, all: usize) -> El {
    let said = format!("Show all {all}");
    ui::tap(format!("all/{key}"), &said)
        .w_full()
        .center()
        .h(32.0)
        .fill(ground())
        .hover(theme::hover())
        .child(text(said.clone()).font(type_::SMALL).color(theme::muted()))
        .on_press(move |s: &mut State| _ = s.analytics.all.insert(key))
}

/// A row that goes somewhere.
pub fn opens(line: El, label: &str) -> El {
    line.role("button").label(label.to_owned()).focusable(true).hover(theme::raised())
}

pub fn cell(said: impl Into<String>) -> El {
    text(said.into()).font(CELL).color(theme::fg()).shrink().truncate()
}

pub fn dim(said: impl Into<String>) -> El {
    text(said.into()).font(CELL).color(theme::muted()).shrink().truncate()
}

pub fn pale(said: impl Into<String>) -> El {
    text(said.into()).font(CELL).color(theme::faint()).shrink().truncate()
}

/// A number, with what it is of it all.
pub fn with(said: impl Into<String>, rest: impl Into<String>) -> El {
    row().gap(4.0).items_center().child(cell(said)).child(pale(format!("· {}", rest.into())))
}

/// What the colours stand for.
pub fn legend(all: impl IntoIterator<Item = (Color, String, &'static str)>, note: &'static str) -> El {
    let words = |said: String, ink| text(said).font(TextStyle::new(11.5, 400.0)).color(ink);
    let one = |(color, said, help): (Color, String, &'static str)| {
        let it = row().gap(6.0).items_center().child(swatch_of(color)).child(words(said, theme::muted()));
        if help.is_empty() { it } else { it.help(help) }
    };
    let note = (!note.is_empty()).then(|| words(note.to_owned(), theme::faint()));
    row().key("legend").w_full().flex_wrap().gap(14.0).pt(8.0).children(all.into_iter().map(one)).children(note)
}

pub struct Bar {
    pub day: Day,
    /// From the bottom up: a colour, and how much of the chart's height it has.
    pub parts: Vec<(Color, f64)>,
    pub tip: String,
}

pub struct Bars {
    pub key: &'static str,
    pub title: &'static str,
    pub height: f32,
    /// The lines across: how high, and what is said of each.
    pub ticks: Vec<(f64, String)>,
    pub bars: Vec<Bar>,
    pub today: Option<Day>,
    pub foot: Option<El>,
}

/// What stands left of the bars, for the lines' names.
const AXIS: f32 = 44.0;

impl Bars {
    pub fn view(self, width: f32) -> El {
        let inner = width - 32.0;
        let high = self.height;
        let lines = self.ticks.iter().map(|(at, said)| {
            let y = high * (1.0 - *at as f32);
            let name = text(said.clone()).font(TextStyle::new(10.5, 400.0)).color(theme::faint());
            row()
                .key(format!("tick/{said}"))
                .absolute(0.0, y - 7.0)
                .w(inner)
                .h(14.0)
                .items_center()
                .gap(6.0)
                .inert()
                .child(row().w(AXIS - 6.0).child(spacer()).child(name))
                .child(el().w(0.0).grow(1.0).h(1.0).fill(theme::fg().alpha(0.07)))
        });
        let (count, every) = (self.bars.len(), self.bars.len().div_ceil(16).max(1));
        let names = self.bars.iter().enumerate().map(|(i, b)| {
            let said = match i % every {
                0 if count <= 7 => b.day.say("%a %-d"),
                0 => b.day.of_month().to_string(),
                _ => String::new(),
            };
            let ink = if self.today == Some(b.day) { theme::fg() } else { theme::faint() };
            row().w(0.0).grow(1.0).center().child(text(said).font(TextStyle::new(10.5, 400.0)).color(ink))
        });
        let names = row().key("days").w(inner).pl(AXIS).gap(2.0).pt(4.0).children(names.collect::<Vec<_>>());
        let bars = self.bars.into_iter().map(|b| {
            let last = b.parts.len().saturating_sub(1);
            let parts = b.parts.into_iter().enumerate().rev().map(|(i, (color, at))| {
                let r = if i == last { 4.0 } else { 0.0 };
                el().w_full().h((high * at as f32 - 2.0).max(2.0)).corners([r, r, 0.0, 0.0]).fill(color)
            });
            col()
                .key(format!("bar/{}", b.day))
                .role("img")
                .label(b.tip.clone())
                .help(b.tip)
                .w(0.0)
                .grow(1.0)
                .h(high)
                .radius(3.0)
                .gap(2.0)
                .hover(theme::hover())
                .child(spacer())
                .children(parts)
        });
        let plot = el().key("plot").w(inner).h(high).children(lines).child(row().w(inner).h(high).pl(AXIS).gap(2.0).children(bars));
        let title = (!self.title.is_empty()).then(|| text(self.title).font(CELL).color(theme::muted()).pb(12.0));
        boxed(title).key(self.key).padding(16.0).child(plot).child(names).children(self.foot)
    }
}

/// The mark of a part that folds.
pub fn fold(open: bool) -> El {
    ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::faint())
}
