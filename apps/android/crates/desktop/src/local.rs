//! The board of this computer: what the connect screen offers of it, and the screens while its server starts and when it
//! doesn't (apps/desktop/src/main/{Servers,pages}.ts).

use rune::tok::TextStyle;
use rune::{El, Tx, col, row, text};

pub mod place;
pub mod said;
mod server;
mod versions;

use self::place::Place;
use self::said::Step;
use self::server::{Fault, Now, Server, Shown};
use crate::state::{Phase, State};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, settings};

#[derive(Default)]
pub struct Ui {
    /// The server that is used, and with it whether the board is this computer's.
    server: Option<Server>,
    shown: Option<Shown>,
}

/// What the connect screen says of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    port: u16,
    data: String,
}

/// What this computer has to offer, when it can run a server or has had one. Not asked in a scene or a test.
pub fn offer(s: &State) -> Option<Offer> {
    let place = s.launched.then(Place::here)??;
    (place.token().is_some() || place.choose(&[]).is_some()).then(|| Offer { port: place.port, data: place.data.display().to_string() })
}

impl State {
    /// The board is that of this computer, whose server the app looks after.
    pub fn is_here(&self) -> bool {
        self.local.server.is_some()
    }

    /// Uses this computer's board, and starts its server if none runs.
    pub fn use_this_computer(&mut self) {
        let Some(place) = self.launched.then(Place::here).flatten() else { return };
        self.leave_board();
        self.local = Ui { server: Some(Server::begin(place, self.wake())), shown: None };
        self.phase = Phase::Local;
    }
}

/// Lets go of this computer's server, which stops when no other window uses it. `then` runs once that is done.
pub fn release(s: &mut State, then: impl FnOnce() + Send + 'static) {
    match std::mem::take(&mut s.local).server {
        Some(server) => server.stop(then),
        None => then(),
    }
}

/// Follows the server. True when there is something new to show.
pub fn poll(s: &mut State) -> bool {
    let Some(shown) = s.local.server.as_ref().map(Server::shown) else { return false };
    if s.local.shown.as_ref() == Some(&shown) {
        return false;
    }
    match &shown.now {
        Now::Up(link) if s.phase == Phase::Local || s.link != *link => {
            let link = link.clone();
            s.use_board(link);
            s.keep();
        }
        // While it is started again the board stays, and says that it reconnects.
        Now::Failed(_) if s.phase == Phase::Board => {
            s.leave_board();
            s.phase = Phase::Local;
        }
        Now::Up(_) | Now::Starting(_) | Now::Failed(_) => {}
    }
    s.local.shown = Some(shown);
    true
}

/// The `PATH` that what this app starts gets. Slow, as the person's shell says it when the app was started from a desktop.
pub fn path() -> String {
    Place::here().map(|place| server::path(&place)).unwrap_or_default()
}

/// What this computer's server is doing as it starts, for whoever waits for it.
pub fn starting(s: &State) -> Option<&Step> {
    let shown = s.local.shown.as_ref()?;
    match &shown.now {
        Now::Starting(step) => Some(step),
        Now::Up(_) => shown.again.as_ref(),
        Now::Failed(_) => None,
    }
}

/// This computer's server is gone, and the app didn't start it: whether to start one is the person's to say.
pub fn is_away(s: &State) -> bool {
    s.local.shown.as_ref().is_some_and(|shown| shown.away)
}

pub fn retry(s: &mut State, skip_backup: bool) {
    if let Some(server) = &s.local.server {
        server.retry(skip_backup);
    }
}

fn elsewhere(s: &mut State, _: &mut Tx) {
    release(s, || {});
    crate::connect::enter(s);
    s.keep();
}

fn page(title: &str, body: Vec<El>) -> El {
    let title = text(title.to_owned()).key("title").role("heading").font(TextStyle::new(20.0, 600.0)).color(theme::fg());
    let head = row().key("head").items_center().gap(12.0).child(ui::icon(&icons::HUNTAWAY, 32.0, theme::accent())).child(title);
    let body = col().w(520.0).max_w_full().gap(16.0).py(64.0).child(head).children(body);
    ui::scroller("local/scroll").h_full().items_center().px(20.0).child(body)
}

fn log(lines: &[String]) -> Option<El> {
    let said = lines.join("\n");
    let said = text(said).key("text").w_full().wrap_anywhere().selectable(true).font(type_::KEY).color(theme::muted());
    let boxed =
        col().key("local/log").role("log").label("What the server said").w_full().padding(12.0).radius(8.0).fill(theme::panel2()).border(1.0, theme::line());
    (!lines.is_empty()).then(|| boxed.child(said))
}

pub fn view(s: &State) -> El {
    let none = Shown { now: Now::Starting(Step::new("Looking for the server")), again: None, away: false, log: Vec::new() };
    let shown = s.local.shown.as_ref().unwrap_or(&none);
    match &shown.now {
        Now::Starting(step) => starts(step, &shown.log),
        Now::Up(_) => starts(&Step::new("Opening the board"), &shown.log),
        Now::Failed(fault) => failed(fault, &shown.log),
    }
}

fn starts(step: &Step, lines: &[String]) -> El {
    let what = text(format!("{}…", step.what)).key("what").role("status").font(type_::TITLE).color(theme::fg());
    let head = row().key("step").items_center().gap(10.0).child(ui::spinner(16.0, theme::accent())).child(what);
    let other = ui::button("local/elsewhere", "Use another board", Kind::Ghost, Look::default()).on_press(elsewhere);
    let mut body = vec![head];
    body.extend(step.more.as_ref().map(|more| ui::prose(more).key("more")));
    body.extend(step.part.map(|part| settings::bar(part).key("part")));
    body.extend(log(lines));
    body.push(row().key("foot").child(other));
    page("Huntaway", body)
}

fn failed(fault: &Fault, lines: &[String]) -> El {
    let title = fault.title.as_deref().unwrap_or("Huntaway couldn't start");
    let mut body = vec![ui::error_text(&fault.why).key("local/why")];
    body.extend(fault.backup.as_ref().map(|b| {
        let hint = match b.reason.as_str() {
            "space" => format!(
                "A new version changes the database, and it is copied first so that nothing is lost. Make room on the disk that has {} and try again.",
                b.dir
            ),
            "permissions" => {
                format!("A new version changes the database, and it is copied first so that nothing is lost. Let Huntaway write to {} and try again.", b.dir)
            }
            _ => "A new version changes the database, and it is copied first so that nothing is lost.".to_owned(),
        };
        ui::prose(format!("{hint} Without a copy there is no way back to the version before.")).key("local/backup")
    }));
    body.extend(log(lines));
    let without = || ui::button("local/unsaved", "Start without a backup", Kind::Danger, Look::default()).on_press(|s: &mut State| retry(s, true));
    body.push(
        row()
            .key("foot")
            .flex_wrap()
            .gap(8.0)
            .child(ui::button("local/retry", "Try again", Kind::Primary, Look::default()).on_press(|s: &mut State| retry(s, false)))
            .children(fault.backup.is_some().then(without))
            .child(ui::button("local/elsewhere", "Use another board", Kind::Ghost, Look::default()).on_press(elsewhere)),
    );
    page(title, body)
}

/// What the connect screen has of this computer.
pub fn offered(offer: &Offer) -> El {
    let said = format!("Its tasks and settings are in {}. Huntaway's server is started on port {} if it doesn't run.", offer.data, offer.port);
    col()
        .key("connect/here")
        .w_full()
        .gap(8.0)
        .child(text("This computer").role("heading").font(type_::TITLE).color(theme::fg()))
        .child(ui::prose(said).key("said"))
        .child(row().key("foot").child(ui::button("local/use", "Use this computer's board", Kind::Primary, Look::default()).on_press(State::use_this_computer)))
}

/// As when a server that something else started is gone, for scenes.
pub fn pretend_away(s: &mut State) {
    s.local.shown = Some(Shown { now: Now::Up(s.link.clone()), again: None, away: true, log: Vec::new() });
}

/// A look at the screens, for scenes.
pub fn pretend(s: &mut State, step: Option<Step>) {
    let log = ["huntaway 9.1.0 didn't start (The server exited with code 1.)", "[12:00:01.204] INFO: opening ~/.local/share/huntaway-effect/huntaway.db"];
    let backup = said::NoBackup { reason: "space".into(), why: "no space is left on the disk".into(), dir: "~/.local/share/huntaway-effect/backups".into() };
    let fault = || Fault { title: None, why: "It couldn't back up the database: no space is left on the disk".into(), backup: Some(backup) };
    let now = step.map_or_else(|| Now::Failed(fault()), Now::Starting);
    s.phase = Phase::Local;
    s.local.shown = Some(Shown { now, again: None, away: false, log: log.map(str::to_owned).to_vec() });
}

pub fn pretend_offer() -> Offer {
    Offer { port: place::PORT, data: "~/.local/share/huntaway-effect".into() }
}
