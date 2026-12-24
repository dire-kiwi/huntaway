//! Settings: its tabs, and the parts that their panels are made of (apps/web/src/components/settings/{Settings,parts}.tsx).

pub mod archived;
pub mod assistant;
pub mod experiments;
pub mod keys;
pub mod network;
pub mod notify;
pub mod plugins;
pub mod voice;

use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, Side, col, el, row, spacer, text};
use serde::{Deserialize, Serialize};

use crate::page::Page;
use crate::state::{State, Top};
use crate::theme::{self, type_};
use crate::{icons, ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Archived,
    Plugins,
    Assistant,
    #[default]
    Notifications,
    Shortcuts,
    Voice,
    Network,
    Experiments,
}

/// The tabs, those that belong together in one list.
const GROUPS: &[&[Tab]] =
    &[&[Tab::Archived], &[Tab::Plugins, Tab::Assistant], &[Tab::Notifications, Tab::Shortcuts, Tab::Voice], &[Tab::Network, Tab::Experiments]];

impl Tab {
    fn about(self) -> (&'static str, &'static str, &'static Icon) {
        match self {
            Self::Archived => ("archived", "Archived projects", &icons::ARCHIVE),
            Self::Plugins => ("plugins", "Plugins", &icons::BLOCKS),
            Self::Assistant => ("assistant", "Assistant", &icons::BOT),
            Self::Notifications => ("notifications", "Notifications", &icons::BELL),
            Self::Shortcuts => ("shortcuts", "Keyboard shortcuts", &icons::KEYBOARD),
            Self::Voice => ("voice", "Voice input", &icons::MIC),
            Self::Network => ("network", "Network access", &icons::WIFI),
            Self::Experiments => ("experiments", "Experiments", &icons::FLASK_CONICAL),
        }
    }

    fn is_shown(self, s: &State) -> bool {
        match self {
            Self::Archived | Self::Assistant => !s.board.profiles.is_empty(),
            _ => true,
        }
    }

    fn panel(self, s: &State) -> El {
        match self {
            Self::Archived => archived::panel(s),
            Self::Plugins => plugins::panel(s),
            Self::Assistant => assistant::panel(s),
            Self::Notifications => notify::panel(s),
            Self::Shortcuts => keys::panel(s),
            Self::Voice => voice::panel(s),
            Self::Network => network::panel(s),
            Self::Experiments => experiments::panel(s),
        }
    }
}

#[derive(Default)]
pub struct Ui {
    pub archived: archived::Ui,
    pub experiments: experiments::Ui,
    pub keys: keys::Ui,
    pub network: network::Ui,
    pub push: notify::Ui,
    pub voice: voice::Ui,
}

/// The line of the sidebar.
pub fn entry(s: &State) -> El {
    let on = matches!(s.page, Page::Settings(_));
    let mark = ui::icon(&icons::SETTINGS, 15.0, if on { theme::fg() } else { theme::muted() });
    crate::sidebar::item("settings".into(), "Settings", on, mark, None).on_press(|s: &mut State| s.visit(Page::Settings(Tab::default())))
}

/// A page of tabs down its side, and the one that is shown.
pub struct Shell<'a> {
    pub key: &'static str,
    pub title: El,
    pub label: &'a str,
    pub tabs: Vec<Vec<El>>,
    pub body: El,
}

impl Shell<'_> {
    pub fn view(self, width: f32) -> El {
        let head = row().key("header").w_full().h(48.0).px(20.0).gap(10.0).items_center().child(self.title);
        let mut lines = Vec::new();
        for (i, group) in self.tabs.into_iter().filter(|g| !g.is_empty()).enumerate() {
            if i > 0 {
                lines.push(col().key(format!("between/{i}")).w_full().px(10.0).py(8.0).child(ui::line()));
            }
            lines.extend(group);
        }
        let inner = (width - 48.0).min(896.0);
        let nav = col().key("tabs").role("tablist").label(self.label).w(192.0).gap(2.0).children(lines);
        let panel = col().key("panel").role("tabpanel").w(0.0).grow(1.0).child(self.body);
        let both = row().key("both").w(inner).items_start().gap(40.0).py(24.0).child(nav).child(panel);
        col()
            .key(self.key)
            .w(width)
            .h_full()
            .fill(theme::bg())
            .child(head)
            .child(ui::line())
            .child(ui::scroller(format!("{}/scroll", self.key)).grow(1.0).items_center().child(both))
    }
}

/// A line of [`Shell::tabs`].
pub fn tab(key: String, label: &str, glyph: &'static Icon, on: bool) -> El {
    ui::tap(key, label)
        .role("tab")
        .a11y_selected(on)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(10.0)
        .radius(6.0)
        .fill(if on { theme::raised() } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(ui::icon(glyph, 14.0, if on { theme::accent() } else { theme::faint() }))
        .child(text(label.to_owned()).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate())
}

pub fn view(s: &State, shown: Tab, width: f32) -> El {
    let shown = if shown.is_shown(s) { shown } else { Tab::default() };
    let line = |of: &Tab| {
        let (of, (id, label, glyph)) = (*of, of.about());
        tab(format!("settings/{id}"), label, glyph, of == shown).on_press(move |s: &mut State| s.visit(Page::Settings(of)))
    };
    let tabs = GROUPS.iter().map(|g| g.iter().filter(|t| t.is_shown(s)).map(line).collect()).collect();
    let title = text("Settings").role("heading").font(type_::TITLE).color(theme::fg());
    let body = shown.panel(s).key(shown.about().0);
    Shell { key: "settings-page", title, label: "Settings", tabs, body }.view(width)
}

/// What there is to know, behind a question mark.
pub fn help(label: &str, said: &'static str) -> El {
    let (key, about) = (format!("help/{label}"), label.to_owned());
    let open = key.clone();
    ui::tap(key, format!("About {label}"))
        .center()
        .size(18.0, 18.0)
        .radius(9.0)
        .hover(theme::hover())
        .child(ui::icon(&icons::CIRCLE_QUESTION_MARK, 13.0, theme::faint()))
        .on_press(move |s: &mut State| s.top.push(Top::Help { anchor: open.clone(), label: about.clone(), said }))
}

pub fn help_view(anchor: &str, label: &str, said: &str) -> El {
    let parts = said.split('\n').map(|p| text(p.to_owned()).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::fg()).w_full().wrap());
    let card =
        ui::popover("help", anchor, Side::Bottom, Align::Start, 320.0).role("dialog").label(format!("About {label}")).padding(12.0).gap(8.0).children(parts);
    if ui::covered() { card } else { card.modal_tx(true, State::close_top) }
}

/// The top of a panel.
#[derive(Default)]
pub struct Heading {
    pub title: &'static str,
    pub about: String,
    pub help: Option<&'static str>,
    pub right: Vec<El>,
}

impl Heading {
    pub fn view(self) -> El {
        let line = row()
            .w_full()
            .min_h(28.0)
            .items_center()
            .gap(6.0)
            .child(text(self.title).role("heading").font(TextStyle::new(15.0, 600.0)).color(theme::fg()))
            .children(self.help.map(|said| help(self.title, said)))
            .child(spacer().key("space"))
            .children(self.right);
        let about = (!self.about.is_empty()).then(|| text(self.about).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::faint()).w_full().wrap());
        col().key("heading").w_full().gap(4.0).child(line).children(about)
    }
}

/// A panel under its heading.
pub fn panel(heading: Heading, body: Vec<El>) -> El {
    col().w_full().gap(20.0).child(heading.view()).children(body)
}

/// A part of a panel under a name of its own.
pub fn group(title: &'static str, said: Option<&'static str>, body: Vec<El>) -> El {
    let name = row()
        .items_center()
        .gap(6.0)
        .child(text(title).role("heading").font(TextStyle::new(13.0, 600.0)).color(theme::fg()))
        .children(said.map(|said| help(title, said)));
    col().key(format!("group/{title}")).w_full().gap(16.0).child(ui::line()).child(name).children(body)
}

/// Lines in a box, a rule between each two.
pub fn boxed(key: &str, lines: Vec<El>) -> El {
    let mut all = Vec::new();
    for (i, line) in lines.into_iter().enumerate() {
        if i > 0 {
            all.push(ui::line().key(format!("rule/{i}")));
        }
        all.push(line);
    }
    col().key(key.to_owned()).w_full().radius(10.0).border(1.0, theme::line()).children(all)
}

/// A line of [`boxed`]: what it is, with more below it, and what can be done to its right.
pub fn entry_line(key: String, title: El, more: Option<El>, right: Vec<El>) -> El {
    let words = col().w(0.0).grow(1.0).gap(2.0).child(title).children(more);
    row().key(key).w_full().items_center().gap(10.0).px(16.0).py(10.0).child(words).children(right)
}

pub fn faint(said: impl Into<String>) -> El {
    text(said.into()).font(type_::SMALL.lh(17.0)).color(theme::faint()).w_full().wrap()
}

/// A key, as it is on a keyboard.
pub fn key_cap(said: &str) -> El {
    row()
        .center()
        .h(20.0)
        .min_w(20.0)
        .px(6.0)
        .radius(4.0)
        .fill(theme::raised())
        .border(1.0, theme::line())
        .child(text(said.to_owned()).font(TextStyle::new(11.0, 500.0).mono()).color(theme::muted()))
}

/// How much of something is done, `part` of 1.
pub fn bar(part: f32) -> El {
    let part = part.clamp(0.0, 1.0);
    let done = (part > 0.0).then(|| el().key("done").h_full().w(0.0).grow(part).radius(2.0).fill(theme::accent()));
    let rest = (part < 1.0).then(|| el().key("rest").h_full().w(0.0).grow(1.0 - part));
    row().w_full().h(4.0).radius(2.0).fill(theme::raised()).children(done).children(rest)
}
