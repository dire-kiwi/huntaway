//! Settings: its tabs, and the parts that their panels are made of (apps/web/src/components/settings/{Settings,parts}.tsx).

pub mod archived;
pub mod assistant;
pub mod configs;
pub mod experiments;
pub mod host;
pub mod hosts;
pub mod keys;
pub mod network;
pub mod notify;
pub mod plugins;
pub mod profiles;
pub mod server;
pub mod service;
pub mod signins;
pub mod spaces;
pub mod telemetry;
pub mod tools;
pub mod voice;

use std::borrow::Cow;
use std::collections::HashMap;

use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, Key, KeyEvent, Side, Tx, col, el, row, spacer, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::action::{self, Action};
use crate::page::Page;
use crate::state::{Over, State, Top};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Hosts,
    Profiles,
    Archived,
    Configs,
    Tools,
    Plugins,
    Assistant,
    #[default]
    Notifications,
    Shortcuts,
    Voice,
    Network,
    Server,
    Experiments,
}

/// The tabs, those that belong together in one list.
const GROUPS: &[&[Tab]] = &[
    &[Tab::Hosts, Tab::Profiles, Tab::Archived],
    &[Tab::Configs, Tab::Tools, Tab::Plugins, Tab::Assistant],
    &[Tab::Notifications, Tab::Shortcuts, Tab::Voice],
    &[Tab::Server, Tab::Network, Tab::Experiments],
];

impl Tab {
    fn about(self) -> (&'static str, &'static str, &'static Icon) {
        match self {
            Self::Hosts => ("hosts", "Hosts", &icons::NETWORK),
            Self::Profiles => ("profiles", "Profiles", &icons::USERS),
            Self::Configs => ("configs", "Agent configs", &icons::KEY_ROUND),
            Self::Tools => ("tools", "Skills and MCP", &icons::PUZZLE),
            Self::Archived => ("archived", "Archived projects", &icons::ARCHIVE),
            Self::Plugins => ("plugins", "Plugins", &icons::BLOCKS),
            Self::Assistant => ("assistant", "Assistant", &icons::BOT),
            Self::Notifications => ("notifications", "Notifications", &icons::BELL),
            Self::Shortcuts => ("shortcuts", "Keyboard shortcuts", &icons::KEYBOARD),
            Self::Voice => ("voice", "Voice input", &icons::MIC),
            Self::Network => ("network", "Network access", &icons::WIFI),
            Self::Server => ("server", "Server", &icons::SERVER),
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
            Self::Hosts => hosts::panel(s),
            Self::Profiles => profiles::panel(s),
            Self::Configs => configs::panel(s),
            Self::Tools => tools::panel(s),
            Self::Archived => archived::panel(s),
            Self::Plugins => plugins::panel(s),
            Self::Assistant => assistant::panel(s),
            Self::Notifications => notify::panel(s),
            Self::Shortcuts => keys::panel(s),
            Self::Voice => voice::panel(s),
            Self::Network => network::panel(s),
            Self::Server => server::panel(s),
            Self::Experiments => experiments::panel(s),
        }
    }
}

/// A dialog of a tab or of a host's page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Dialog {
    AddHost,
    Join,
    /// Of a host's server, by its id: a restart, an update or a way back.
    Restart(String),
    Service(String),
    NewSpace(String),
    /// Signs a Space of a host in as a browser there is.
    Bring {
        host: String,
        space: String,
    },
    Profile,
    Config,
    CopyLogin,
    /// The site sign-ins of a profile, and one of them.
    SignIns {
        host: String,
        profile: String,
    },
    SignIn,
    /// Which site to sign a Space of a host in to.
    SignInTo {
        host: String,
        space: String,
    },
    Skill,
    Server,
    Source,
    /// A delivery to a project's webhook.
    TestDelivery,
    AddProject,
    Workflow,
    /// Something new to learn.
    Subject,
}

pub fn dialog(s: &State, of: &Dialog, (width, height): (f32, f32)) -> El {
    match of {
        Dialog::AddHost => hosts::add_view(s),
        Dialog::Join => hosts::join_view(s),
        Dialog::Restart(host) => server::restart_view(s, host),
        Dialog::Service(host) => service::view(s, host),
        Dialog::NewSpace(host) => spaces::new_view(s, host),
        Dialog::Bring { host, space } => spaces::bring_view(s, host, space),
        Dialog::Profile => profiles::form_view(s, height),
        Dialog::Config => configs::form_view(s, height),
        Dialog::CopyLogin => configs::copy_view(s, height),
        Dialog::SignIns { host, profile } => signins::list_view(s, host, profile),
        Dialog::SignIn => signins::form_view(s, height),
        Dialog::SignInTo { host, space } => signins::space_view(s, host, space, height),
        Dialog::Skill => tools::skill_view(s, height),
        Dialog::Server => tools::server_view(s, height),
        Dialog::Source => tools::source_view(s, height),
        Dialog::TestDelivery => crate::automations::test::view(s, height),
        Dialog::AddProject => crate::add_project::view(s, height),
        Dialog::Workflow => crate::project::workflows::editor(s, width, height),
        Dialog::Subject => crate::learn::new_view(s, height),
    }
}

/// Opens `of`: over the dialog it is opened from, if there is one.
pub fn open(s: &mut State, of: Dialog) {
    *s.settings.opened.entry(of.clone()).or_default() += 1;
    if s.over.is_some() {
        s.top.push(Top::Settings(of));
    } else {
        s.over = Some(Over::Settings(of));
    }
}

pub fn is_open(s: &State, of: &Dialog) -> bool {
    matches!(&s.over, Some(Over::Settings(open)) if open == of) || s.top.iter().any(|top| matches!(top, Top::Settings(open) if open == of))
}

/// Which opening of `of` it is that is open now, so that what is answered late can tell its own from a later one.
pub fn opening(s: &State, of: &Dialog) -> Option<u64> {
    is_open(s, of).then(|| s.settings.opened.get(of).copied().unwrap_or_default())
}

/// Closes `of` if it is still open.
pub fn shut(s: &mut State, of: &Dialog) {
    if matches!(&s.over, Some(Over::Settings(open)) if open == of) {
        s.over = None;
    }
    s.top.retain(|top| !matches!(top, Top::Settings(open) if open == of));
}

/// Closes the last dialog that was opened.
pub fn close(s: &mut State, tx: &mut Tx) {
    if matches!(s.top.last(), Some(Top::Settings(_))) { s.close_top(tx) } else { s.close_over(tx) }
}

/// A dialog of what is saved together: Ctrl+Enter saves it from anywhere in it.
pub struct Sheet<'a> {
    pub key: &'a str,
    pub title: &'a str,
    pub width: f32,
    pub body: Vec<El>,
    /// What there is to the left of its buttons.
    pub left: Option<El>,
    /// What the button that saves it says, and whether it can't be yet.
    pub does: &'a str,
    pub off: bool,
    /// What its call is named in [`act`].
    pub act: &'a str,
    pub save: fn(&mut State),
}

impl Sheet<'_> {
    pub fn view(self, s: &State, height: f32) -> El {
        self.leaving("Cancel", s, height)
    }

    /// [`Self::view`], with a button of another name that closes it.
    pub fn leaving(self, leave: &str, s: &State, height: f32) -> El {
        let save = self.save;
        let submits = move |el: El| {
            el.on_key_preview(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
                let submits = k.key == Key::Enter && k.mods.cmd;
                if submits {
                    save(s);
                }
                submits
            })
        };
        let body = col().w_full().pr(8.0).gap(14.0).children(self.body);
        let page = ui::scroller(format!("{}/page", self.key)).max_h((height - 170.0).max(160.0)).child(body);
        let look = Look { icon: None, busy: busy(s, self.act), disabled: self.off };
        let foot = row()
            .w_full()
            .items_center()
            .gap(8.0)
            .children(self.left)
            .child(spacer().key("space"))
            .child(ui::button(format!("{}/cancel", self.key), leave, Kind::Ghost, Look::default()).on_press(close))
            .child(ui::button(format!("{}/go", self.key), self.does, Kind::Primary, look).help("Ctrl+Enter").on_press(move |s: &mut State| save(s)));
        let foot = col().w_full().gap(8.0).children(refused(s, self.act)).child(foot);
        ui::dialog(self.key, self.title, self.width, vec![submits(page)], submits(foot), close)
    }
}

/// Calls `method` on `host` for the control named `key`, which can't be used until it was answered.
pub fn act(
    s: &mut State,
    key: impl Into<String>,
    host: &str,
    method: &'static str,
    payload: Value,
    then: impl FnOnce(&mut State, Option<Value>, &mut Tx) + 'static,
) {
    let key = key.into();
    if !busy(s, &key) {
        action::run(s, host, method, payload, move |s| s.settings.acts.entry(key.clone()).or_default(), then);
    }
}

/// [`act`] of what is written in the dialog `of`, after which `again` has other answers. Where the dialog was closed by
/// the time it is answered, `then` doesn't run: another may be open in its place, with something else written in it.
#[expect(clippy::too_many_arguments, reason = "a call, and the dialog it is for")]
pub fn act_in(
    s: &mut State,
    of: Dialog,
    key: &'static str,
    host: &str,
    method: &'static str,
    payload: Value,
    again: &'static [&'static str],
    then: impl FnOnce(&mut State, Value, &mut Tx) + 'static,
) {
    let Some(client) = s.client.clone().filter(|_| !busy(s, key)) else { return };
    let its = opening(s, &of);
    s.settings.acts.entry(key.into()).or_default().begin();
    s.when(client.call(host, method, payload), move |s, answer, tx| {
        s.reread(again);
        if its.is_none() || opening(s, &of) != its {
            return;
        }
        let (answer, why) = answer.map_or_else(|why| (None, Some(why.text)), |answer| (Some(answer), None));
        s.settings.acts.entry(key.into()).or_default().end(why);
        if let Some(answer) = answer {
            then(s, answer, tx);
        }
    });
}

/// [`act`], for what `again` has other answers after.
pub fn change(s: &mut State, key: impl Into<String>, host: &str, method: &'static str, payload: Value, again: &'static [&'static str]) {
    act(s, key, host, method, payload, move |s, _, _| s.reread(again));
}

pub fn busy(s: &State, key: &str) -> bool {
    s.settings.acts.get(key).is_some_and(Action::busy)
}

/// Why the last [`act`] of `key` was refused.
pub fn refused(s: &State, key: &str) -> Option<El> {
    let why = s.settings.acts.get(key)?.error.as_deref()?;
    Some(ui::error_text(why).key(format!("refused/{key}")))
}

/// Why any of the calls was refused whose names start with `start`.
pub fn refused_in(s: &State, start: &str) -> Vec<El> {
    let mut of: Vec<&String> = s.settings.acts.keys().filter(|k| k.starts_with(start)).collect();
    of.sort();
    of.into_iter().filter_map(|key| refused(s, key)).collect()
}

#[derive(Default)]
pub struct Ui {
    /// The calls of the controls, by what they are named in [`act`].
    pub acts: HashMap<String, Action>,
    /// How often each dialog was opened.
    opened: HashMap<Dialog, u64>,
    pub host: host::Ui,
    pub hosts: hosts::Ui,
    pub server: server::Ui,
    pub spaces: spaces::Ui,
    pub telemetry: Option<telemetry::Form>,
    pub archived: archived::Ui,
    pub experiments: experiments::Ui,
    pub keys: keys::Ui,
    pub network: network::Ui,
    pub push: notify::Ui,
    pub voice: voice::Ui,
    pub profile: Option<profiles::Form>,
    pub config: configs::Ui,
    pub signins: signins::Ui,
    pub tools: tools::Ui,
}

/// The line of the sidebar.
pub fn entry(s: &State) -> El {
    let on = matches!(s.page, Page::Settings(_) | Page::Host(_));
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
    /// What stays below it as it is scrolled.
    pub foot: Option<El>,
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
            .children(self.foot.map(|foot| col().key("foot").w_full().child(ui::line()).child(foot)))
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
    Shell { key: "settings-page", title, label: "Settings", tabs, body, foot: None }.view(width)
}

/// What there is to know, behind a question mark.
pub fn help(label: &str, said: impl Into<Cow<'static, str>>) -> El {
    let (key, about, said) = (format!("help/{label}"), label.to_owned(), said.into());
    let open = key.clone();
    ui::tap(key, format!("About {label}"))
        .center()
        .size(18.0, 18.0)
        .radius(9.0)
        .hover(theme::hover())
        .child(ui::icon(&icons::CIRCLE_QUESTION_MARK, 13.0, theme::faint()))
        .on_press(move |s: &mut State| s.top.push(Top::Help { anchor: open.clone(), label: about.clone(), said: said.clone() }))
}

pub fn help_view(anchor: &str, label: &str, said: &str) -> El {
    let parts = said.split('\n').map(|p| text(p.to_owned()).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::fg()).w_full().wrap());
    let card =
        ui::popover("help", anchor, Side::Bottom, Align::Start, 320.0).role("dialog").label(format!("About {label}")).padding(12.0).gap(8.0).children(parts);
    let more = (label == "Workflows").then(|| crate::guide::link("help/guide", "Workflows in the guide", "workflows", "").self_start());
    let card = card.children(more);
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

/// A part of a host's page: what it is, and what can be done with all of it to the right.
pub fn part(title: &str, about: &str, right: Vec<El>, body: Vec<El>) -> El {
    let name = text(title.to_owned()).role("heading").font(TextStyle::new(14.0, 600.0)).color(theme::fg());
    let head = row().key("head").w_full().min_h(28.0).items_center().gap(8.0).child(name).child(spacer().key("space")).children(right);
    let about = (!about.is_empty()).then(|| faint(about).key("about"));
    col().key(format!("part/{title}")).w_full().gap(10.0).child(head).children(about).children(body)
}

/// A control under its name, with what there is to know of it behind a question mark.
pub fn field(label: &str, said: &'static str, control: El) -> El {
    let name = row().items_center().gap(4.0).child(text(label.to_owned()).font(type_::SMALL).color(theme::muted())).child(help(label, said));
    col().key(format!("field/{label}")).w_full().gap(4.0).child(name).child(control)
}

/// Something that is on or off, with what there is to know of it behind a question mark.
pub fn switched(key: &str, label: &str, on: bool, said: impl Into<Cow<'static, str>>, press: impl Fn(&mut State) + 'static) -> El {
    let switch = form::switch(key, label, on, true).on_press(move |s: &mut State| press(s));
    row().key(format!("switched/{key}")).items_center().gap(6.0).child(switch).child(help(label, said))
}

/// Something to be careful of.
pub fn warning(said: impl Into<String>) -> El {
    let words = text(said.into()).font(type_::SMALL.lh(17.0)).color(theme::amber_ink()).w(0.0).grow(1.0).wrap();
    let mark = row().h(17.0).items_center().child(ui::icon(&icons::CIRCLE_ALERT, 13.0, theme::amber()));
    row().w_full().items_start().gap(8.0).padding(10.0).radius(8.0).fill(theme::amber().alpha(0.1)).child(mark).child(words)
}

/// What a host is doing meanwhile.
pub fn going(said: impl Into<String>) -> El {
    row().key("going").w_full().items_center().gap(8.0).child(ui::spinner(12.0, theme::accent())).child(faint(said).w(0.0).grow(1.0))
}

/// A line that can be read in the browser.
pub fn link(key: &str, said: &str, url: &str) -> El {
    let url = url.to_owned();
    ui::tap(key, said)
        .gap(4.0)
        .child(text(said.to_owned()).font(type_::SMALL).color(theme::accent()))
        .child(ui::icon(&icons::EXTERNAL_LINK, 11.0, theme::accent()))
        .on_press(move |s: &mut State, tx: &mut Tx| browse(s, &url, tx))
}

pub fn browse(s: &mut State, url: &str, tx: &mut Tx) {
    if let Err(why) = tx.open_url(url) {
        s.say(format!("Couldn't open {url}: {why}"));
    }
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
