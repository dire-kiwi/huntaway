//! What is around the screens: the header, the tab bar, the screens opened over the tabs and how they come and go, the
//! sheet over it all, and the word that the board is away.

use std::cell::{Cell, RefCell};

use huntaway_client::logic::board::profile_names;
use huntaway_client::model::Session;
use rune::tok::TextStyle;
use rune::{BackGestureEvent, Cx, Drag, Edge, El, Key, KeyEvent, Live, Phase as Touch, Spring, SpringPair, SwipeEdge, Transition, Tx, col, el, row, text};

use crate::icons::{self, Icon};
use crate::screens::{assistant, board, connect, docs, inbox, new_task, page, task, tasks};
use crate::state::{Phase, Screen, Sheet, State, Tab};
use crate::theme::{self, radius, space, type_};
use crate::ui;

const HEADER: f32 = 56.0;
const TAB_BAR: f32 = 56.0;
/// How far a covered screen stands aside, of the window's width.
const ASIDE: f32 = 0.25;

/// The tabs in order: their names, and their icons at rest and shown.
const TABS: [(Tab, &str, Icon, Icon); 5] = [
    (Tab::Inbox, "Inbox", icons::FILE_TRAY_OUTLINE, icons::FILE_TRAY),
    (Tab::Tasks, "Tasks", icons::LIST_OUTLINE, icons::LIST),
    (Tab::Assistant, "Assistant", icons::SPARKLES_OUTLINE, icons::SPARKLES),
    (Tab::Docs, "Docs", icons::DOCUMENT_TEXT_OUTLINE, icons::DOCUMENT_TEXT),
    (Tab::Board, "Board", icons::HARDWARE_CHIP_OUTLINE, icons::HARDWARE_CHIP),
];

/// How far a finger has swiped each layer aside: the tabs, then each screen of the stack.
#[derive(Default)]
pub struct Ui {
    slides: RefCell<Vec<Live<[f32; 2]>>>,
    zoom: Cell<f32>,
}

impl Ui {
    /// How much bigger than its own size the UI is drawn, for what is placed outside of it.
    pub fn zoom(&self) -> f32 {
        self.zoom.get().max(ui::ZOOM.0)
    }

    fn slide(&self, layer: usize) -> Live<[f32; 2]> {
        let mut slides = self.slides.borrow_mut();
        while slides.len() <= layer {
            slides.push(Live::new([0.0, 0.0]));
        }
        slides[layer].clone()
    }

    /// Puts the top layer `x` to the right, and the one under it as far out from behind it.
    fn swipe(&self, top: usize, x: f32) {
        self.slide(top).snap([x, 0.0]);
        self.slide(top - 1).snap([x * ASIDE, 0.0]);
    }

    fn rest(&self) {
        for slide in self.slides.borrow().iter() {
            slide.set([0.0, 0.0]);
        }
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let zoom = ui::zoom(cx);
    cx.zoom(zoom);
    s.shell.zoom.set(zoom);
    let root = el().key("app").w_full().h_full().fill(theme::bg()).clip_soft(0.0);
    match s.phase {
        Phase::Starting => root.center().child(ui::spinner(24.0, theme::accent())),
        Phase::Connect => root.child(connect_screen(s, false, cx)),
        Phase::Board => {
            let sheet = s.sheet.as_ref().map(|sheet| sheet_view(s, sheet, cx));
            let dim = sheet.is_some().then(|| el().key("sheet-back").pin_all().fill(rune::Color::srgb(0).alpha(0.55)).a11y_hidden());
            root.children(layers(s, cx)).children(banner(s, cx)).children(dim).children(sheet)
        }
    }
}

trait PinAll {
    fn pin_all(self) -> Self;
}

impl PinAll for El {
    fn pin_all(self) -> Self {
        self.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    }
}

/// The tabs and every screen over them. All stay mounted, so going back finds a list where it was left; only the top one and,
/// while they move, the one under it are drawn.
fn layers(s: &State, cx: &mut Cx<State>) -> Vec<El> {
    let (top, width) = (s.stack.len(), cx.window_width());
    let mut layers = Vec::with_capacity(top + 1);
    for at in 0..=top {
        let screen = at.checked_sub(1).map(|i| &s.stack[i]);
        let body = match screen {
            None => tabs(s, cx),
            Some(Screen::Connect) => connect_screen(s, true, cx),
            Some(Screen::Task(t)) => screen_frame(at, task::header(s, t), task::view(s, t, cx), cx),
            Some(Screen::Page(p)) => {
                let body = col().pb(banner_room(s)).child(page::view(s, p, cx).w_full().grow(1.0).min_h(0.0));
                screen_frame(at, page::header(s, p), body, cx)
            }
        };
        let layer = el()
            .key(format!("layer/{at}"))
            .pin_all()
            .offset(if at < top { -width * ASIDE } else { 0.0 }, 0.0)
            .offset_motion(ui::GLIDE)
            .transition(Transition::move_edge(Edge::Trailing).springs(SpringPair::new(ui::GLIDE, Spring::new(0.28, 0.0))).fade_last(0.01))
            // An element has either a live offset or one of its own, so what a finger moves is inside of what the stack does.
            .child(el().w_full().h_full().fill(theme::bg()).live_offset(s.shell.slide(at).smooth(ui::GLIDE)).child(body));
        layers.push(if at < top { layer.inert().a11y_hidden().hidden(at + 1 < top) } else { layer });
    }
    if top > 0
        && let Some(layer) = layers.pop()
    {
        let typing = cx.keyboard_inset_target() > 0.0;
        layers.push(
            layer.on_edge_drag(SwipeEdge::Left, 24.0, edge_swipe).on_back_gesture(move |s: &mut State, event, tx| back_gesture(s, event, width, typing, tx)),
        );
    }
    layers
}

/// A swipe from the left edge pulls the screen off the one under it.
fn edge_swipe(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    let top = s.stack.len();
    if top == 0 {
        return;
    }
    match d.phase {
        Touch::Down => tx.live_only(),
        Touch::Move => {
            s.shell.swipe(top, d.dx.max(0.0));
            tx.live_only();
        }
        Touch::Up => {
            s.shell.rest();
            if !d.cancelled() && (d.dx > d.w * 0.35 || (d.dx > 24.0 && d.velocity()[0] > 500.0)) {
                leave(s, tx);
            }
        }
    }
}

/// Android's own Back gesture, which shows where it goes while the finger moves.
fn back_gesture(s: &mut State, event: BackGestureEvent, width: f32, typing: bool, tx: &mut Tx) -> bool {
    let top = s.stack.len();
    if top == 0 {
        return false;
    }
    match event {
        BackGestureEvent::Started { .. } => tx.live_only(),
        BackGestureEvent::Progressed { progress, .. } => {
            s.shell.swipe(top, progress * width * 0.3);
            tx.live_only();
        }
        BackGestureEvent::Cancelled => s.shell.rest(),
        BackGestureEvent::Committed => {
            s.shell.rest();
            // With the keyboard up, Back puts the keyboard away: the focused field takes it as Escape.
            if typing {
                return false;
            }
            leave(s, tx);
        }
    }
    true
}

fn leave(s: &mut State, tx: &mut Tx) {
    tx.blur();
    s.back();
}

/// Back, where nothing on the screen took it: Android asks with Escape, and leaves the app when it isn't used.
pub fn on_key(s: &mut State, key: &KeyEvent, _tx: &mut Tx) -> bool {
    key.key == Key::Escape && s.back()
}

/// A bar with a title at a screen's top, below the system's.
fn header(content: El, cx: &Cx<State>) -> El {
    let [top, right, _, left] = ui::safe_area(cx);
    row().role("toolbar").w_full().h(HEADER + top).pt(top).pl(left).pr(right).items_center().child(content)
}

/// What every screen stands in: its header, and a body as high as the keyboard and the system's bars leave.
fn frame(header: El, body: El, foot: f32, cx: &Cx<State>) -> El {
    let [_, right, _, left] = ui::safe_area(cx);
    let body = col().w_full().grow(1.0).min_h(0.0).pl(left).pr(right).pb(foot).child(body.w_full().grow(1.0).min_h(0.0));
    col().w_full().h_full().child(header).child(body)
}

fn foot(cx: &Cx<State>) -> f32 {
    ui::safe_area(cx)[2].max(ui::keyboard(cx))
}

fn screen_frame(at: usize, title: El, body: El, cx: &Cx<State>) -> El {
    let back = ui::icon_button(format!("back/{at}"), "Back", icons::ARROW_BACK, theme::fg()).on_press(leave);
    let bar = row().w_full().h_full().items_center().px(space::XS).gap(space::XS).child(back).child(title.grow(1.0).shrink().min_w(0.0));
    frame(header(bar, cx), body, foot(cx), cx)
}

fn connect_screen(s: &State, over: bool, cx: &mut Cx<State>) -> El {
    let title = ui::header_title("Connect a board");
    let body = connect::view(s, cx);
    if over {
        screen_frame(s.stack.len(), row().child(title), body, cx)
    } else {
        frame(header(row().w_full().px(space::LG).child(title), cx), body, foot(cx), cx)
    }
}

fn tabs(s: &State, cx: &mut Cx<State>) -> El {
    let (title, body) = match s.tab {
        Tab::Inbox => ("Inbox", inbox::view(s, cx)),
        Tab::Tasks => ("Tasks", tasks::view(s, cx)),
        Tab::Assistant => ("Assistant", assistant::view(s, cx)),
        Tab::Docs => ("Docs", col().pb(banner_room(s)).child(docs::view(s, cx).w_full().grow(1.0).min_h(0.0))),
        Tab::Board => ("Board", board::view(s, cx)),
    };
    let profile = matches!(s.tab, Tab::Tasks | Tab::Assistant | Tab::Docs).then(|| profile_button(s)).flatten();
    let bar = row()
        .w_full()
        .pl(space::LG)
        .pr(space::MD)
        .gap(space::SM)
        .items_center()
        .child(text(title).role("heading").font(type_::HEADER).color(theme::fg()).grow(1.0).truncate())
        .children(profile);
    // The assistant's composer needs the room the tab bar takes from the keyboard's.
    let typing = ui::keyboard(cx) > 0.0;
    let hidden = typing && s.tab == Tab::Assistant;
    let below = if hidden { ui::keyboard(cx) } else { (ui::keyboard(cx) - TAB_BAR - ui::safe_area(cx)[2]).max(0.0) };
    let shown = frame(header(bar, cx), body.key(format!("tab/{title}")), below, cx).grow(1.0).min_h(0.0);
    col().w_full().h_full().child(shown.transition(Transition::none())).children((!hidden).then(|| tab_bar(s, cx)))
}

fn tab_bar(s: &State, cx: &Cx<State>) -> El {
    let [_, right, bottom, left] = ui::safe_area(cx);
    let waiting = inbox::waiting(s);
    let tab = |(tab, name, rest, shown): (Tab, &'static str, Icon, Icon)| {
        let on = s.tab == tab;
        let ink = if on { theme::fg() } else { theme::faint() };
        let badge = (tab == Tab::Inbox && waiting > 0).then(|| {
            let count = if waiting > 99 { "99+".to_owned() } else { waiting.to_string() };
            el().absolute(14.0, -5.0)
                .min_w(18.0)
                .h(18.0)
                .px(4.0)
                .center()
                .radius(9.0)
                .fill(theme::amber())
                .child(text(count).font(TextStyle::new(11.0, 700.0)).color(theme::bg()))
        });
        let label = if badge.is_some() { format!("{name}, {waiting} waiting") } else { name.to_owned() };
        ui::tap(format!("tab-bar/{name}"), label)
            .role("tab")
            .a11y_selected(on)
            .grow(1.0)
            .h_full()
            .min_w(0.0)
            .center()
            .child(
                col()
                    .items_center()
                    .gap(3.0)
                    .child(el().child(ui::icon(if on { shown } else { rest }, 23.0, ink)).children(badge))
                    .child(text(name).font(TextStyle::new(11.0, 600.0)).color(ink)),
            )
            .on_press(move |s: &mut State| s.tab = tab)
    };
    row()
        .key("tab-bar")
        .role("tablist")
        .w_full()
        .h(TAB_BAR + bottom)
        .pb(bottom)
        .pl(left)
        .pr(right)
        .fill(theme::panel())
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
        .children(TABS.map(tab))
}

/// The shown profile, where there is more than one to choose from.
fn profile_button(s: &State) -> Option<El> {
    let profile = s.profile().filter(|_| profile_names(&s.board.profiles).len() > 1)?;
    let body = row()
        .h(32.0)
        .gap(4.0)
        .px(space::MD)
        .items_center()
        .radius(radius::PILL)
        .fill(theme::raised())
        .child(ui::icon(icons::PERSON_CIRCLE_OUTLINE, 16.0, theme::muted()))
        .child(text(profile.to_owned()).font(TextStyle::new(14.0, 600.0)).color(theme::fg()).max_w(120.0).truncate())
        .child(ui::icon(icons::CHEVRON_DOWN, 12.0, theme::faint()));
    Some(ui::tap("profile", format!("Profile {profile}")).h(48.0).child(body).on_press(|s: &mut State| s.sheet = Some(Sheet::Profile)))
}

fn sheet_view(s: &State, sheet: &Sheet, cx: &mut Cx<State>) -> El {
    match sheet {
        Sheet::Profile => profile_sheet(s, cx),
        Sheet::Project => tasks::project_sheet(s, cx),
        Sheet::NewTask => new_task::sheet(s, cx),
        Sheet::AskLink(url) => ask_link(url, cx),
        Sheet::Forget => board::forget_sheet(s, cx),
        _ => task::sheet(s, sheet, cx),
    }
}

fn profile_sheet(s: &State, cx: &Cx<State>) -> El {
    let rows = profile_names(&s.board.profiles).into_iter().map(|name| {
        let picked = name.to_owned();
        let lead = ui::icon(icons::PERSON_CIRCLE_OUTLINE, 20.0, theme::muted());
        ui::sheet_row(format!("profile/{name}"), name, None, Some(lead), Some(name) == s.profile(), false).on_press(move |s: &mut State| {
            pick_profile(s, &picked);
            s.sheet = None;
        })
    });
    ui::sheet("Profile", ui::sheet_insets(cx), col().gap(2.0).children(rows), None, State::close_sheet)
}

pub fn pick_profile(s: &mut State, name: &str) {
    s.picked_profile = Some(name.to_owned());
    s.keep();
}

fn ask_link(url: &str, cx: &Cx<State>) -> El {
    let body = col()
        .px(space::SM)
        .gap(space::SM)
        .child(text("It leaves the app, and goes to:").font(type_::MUTED).color(theme::muted()))
        .child(text(url.to_owned()).key("ask-link/url").font(type_::BODY).color(theme::accent()).w_full().wrap_anywhere().selectable(true));
    let confirm = ("Open in the browser", ui::Kind::Primary, Some(icons::OPEN_OUTLINE));
    ui::confirm_sheet("Open this link?", ui::sheet_insets(cx), body, confirm, |s, tx| {
        if let Some(Sheet::AskLink(url)) = s.sheet.take() {
            page::open_in_browser(&url, tx);
        }
    })
}

/// Whether to say that the board is away: `Some(true)` when it turned the phone down.
fn away(s: &State) -> Option<bool> {
    match board::hub_session(s) {
        Session::Unauthorized => Some(true),
        Session::Live => None,
        _ => s.board.loaded.then_some(false),
    }
}

/// A page is a native view, drawn over all of Rune's: it makes room for the banner instead of going under it.
fn banner_room(s: &State) -> f32 {
    if away(s).is_some() { 48.0 } else { 0.0 }
}

/// Says that the board is away, over whatever is shown; tapping it shows the board.
fn banner(s: &State, cx: &Cx<State>) -> Option<El> {
    let refused = away(s)?;
    let (ink, said) = if refused { (theme::red(), "The board turned this phone down") } else { (theme::amber(), "Reconnecting to the board…") };
    let pill = ui::tap("banner", said)
        .gap(space::SM)
        .px(space::MD)
        .h(36.0)
        .radius(radius::PILL)
        .fill(theme::raised())
        .border(1.0, ink.alpha(0.5))
        .child(if refused { ui::icon(icons::LOCK_CLOSED, 14.0, ink) } else { ui::spinner(16.0, ink) })
        .shrink()
        .child(text(said).font(type_::LABEL).color(theme::fg()).truncate())
        .on_press(|s: &mut State| {
            s.stack.clear();
            s.tab = Tab::Board;
        });
    let above = if matches!(s.stack.last(), Some(Screen::Page(_))) { 6.0 } else { TAB_BAR + 6.0 };
    Some(row().key("banner-row").pin(Some(0.0), None, Some(0.0), Some(foot(cx) + above)).px(space::MD).justify_center().child(pill))
}
