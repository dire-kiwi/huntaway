//! Finding a board and pairing with it: a search of the network, or an address typed or pasted.

use huntaway_client::logic::connect::{BOARD_PORT, insecure, parse_board_link, parse_port, pin_of};
use huntaway_client::{BoardLink, FoundBoard, Search};
use rune::tok::TextStyle;
use rune::{Autocapitalize, Cx, El, InputMode, TextEdit, Tx, col, row, spacer, text};

use crate::state::{Phase, Screen, State};
use crate::theme::{self, space, type_};
use crate::ui::{self, Kind, Look};

/// Which of the two ways is being tried, and so where its spinner and its error go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Found,
    Address,
}

#[derive(Default)]
pub struct Ui {
    pub port: TextEdit,
    pub search: Option<Search>,
    pub found: Vec<FoundBoard>,
    pub looking: bool,
    /// The host of the found board whose PIN is asked for.
    pub open: Option<String>,
    pub pin: TextEdit,
    pub link: TextEdit,
    pub secret: TextEdit,
    pub busy: Option<Way>,
    pub error: Option<(Way, String)>,
}

/// Starts the screen: its fields as they begin, and a search.
pub fn enter(s: &mut State) {
    let link = if s.phase == Phase::Board { s.link.url.clone() } else { String::new() };
    s.connect = Ui { port: TextEdit::new(BOARD_PORT.to_string()), link: TextEdit::new(link), ..Ui::default() };
    look(s);
}

fn port(s: &State) -> u16 {
    parse_port(&s.connect.port.text).unwrap_or(BOARD_PORT)
}

fn look(s: &mut State) {
    // The emulator's own computer, or this one.
    let own = if cfg!(target_os = "android") { "10.0.2.2" } else { "127.0.0.1" };
    s.connect.found.clear();
    s.connect.looking = s.launched;
    if !s.launched {
        return;
    }
    s.connect.search = Some(Search::start(port(s), vec![own.to_owned()], s.wake()));
}

/// Takes what the search has found. True when it is something new. The search ends with the screen.
pub fn poll(s: &mut State) -> bool {
    let shown = s.phase == Phase::Connect || s.stack.contains(&Screen::Connect);
    if !shown {
        s.connect.search = None;
        return false;
    }
    let Some(search) = &s.connect.search else { return false };
    let (found, looking) = search.found();
    let changed = found != s.connect.found || looking != s.connect.looking;
    (s.connect.found, s.connect.looking) = (found, looking);
    changed
}

fn run(s: &mut State, way: Way, link: BoardLink, pin: Option<String>) {
    if s.connect.busy.is_some() {
        return;
    }
    s.connect.busy = Some(way);
    s.connect.error = None;
    s.when(huntaway_client::connect(link, pin, huntaway_platform::device_name().to_owned()), move |s, answer, tx| match answer {
        Ok(link) => {
            tx.blur();
            s.use_board(link);
            s.keep();
        }
        Err(why) => {
            s.connect.busy = None;
            s.connect.error = Some((way, why.text));
        }
    });
}

/// Pairs with the opened board, once its PIN is whole.
fn pair(s: &mut State, _: &mut Tx) {
    let url = s.connect.found.iter().find(|b| Some(&b.host_id) == s.connect.open.as_ref()).map(|b| b.url.clone());
    if let Some((url, pin)) = url.zip(pin_of(&s.connect.pin.text)) {
        run(s, Way::Found, BoardLink { url, token: String::new() }, Some(pin));
    }
}

fn go(s: &mut State, _: &mut Tx) {
    match parse_board_link(&s.connect.link.text) {
        Err(why) => s.connect.error = Some((Way::Address, why)),
        Ok(link) if !link.token.is_empty() => run(s, Way::Address, link, None),
        Ok(link) => match pin_of(&s.connect.secret.text) {
            Some(pin) => run(s, Way::Address, link, Some(pin)),
            None => {
                let token = s.connect.secret.text.trim().to_owned();
                run(s, Way::Address, BoardLink { token, ..link }, None);
            }
        },
    }
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    ui::scroller("connect/scroll").child(col().w_full().pb(32.0).gap(4.0).children(on_this_network(s)).children(by_address(s)))
}

fn error(s: &State, way: Way) -> Option<El> {
    s.connect.error.as_ref().filter(|(at, _)| *at == way).map(|(_, why)| ui::error_text(why).key("connect/error"))
}

fn prose(said: &str, ink: rune::Color) -> El {
    text(said.to_owned()).font(type_::MUTED).color(ink).w_full().wrap()
}

fn on_this_network(s: &State) -> Vec<El> {
    let c = &s.connect;
    let right = if c.looking {
        ui::spinner(18.0, theme::faint())
    } else {
        let look_again = Look { small: true, ..Look::default() };
        ui::button("connect/again", "Look again", Kind::Ghost, look_again).on_press(look)
    };
    let title = ui::section("connect/network", "Boards on this network", None, None, None).w(0.0).grow(1.0);
    let head = row().key("connect/head").w_full().items_center().pr(space::MD).child(title).child(right);
    let none = if c.looking {
        "Looking on this phone's Wi-Fi…"
    } else {
        "No board answered. The phone has to be on the same Wi-Fi as the board, and the board listening on the network (its default)."
    };
    let port = ui::input("connect/port", "Port", "", &c.port)
        .single_line()
        .font(TextStyle::new(13.0, 400.0))
        .input_mode(InputMode::Numeric)
        .max_len(5)
        .w(76.0)
        .min_h(32.0)
        .px(8.0)
        .py(7.0)
        .on_edit(|s: &mut State| &mut s.connect.port)
        .on_input_change(|s: &mut State, _| look(s));
    let foot =
        col().key("connect/foot").w_full().px(space::LG).gap(8.0).children(c.found.is_empty().then(|| prose(none, theme::muted()).key("connect/none"))).child(
            row()
                .key("connect/port-row")
                .w_full()
                .gap(space::SM)
                .items_center()
                .child(spacer())
                .child(text("Port").font(type_::FAINT).color(theme::faint()))
                .child(port),
        );
    let mut all = vec![head];
    all.extend(c.found.iter().map(|board| found_row(s, board)));
    all.push(foot);
    all
}

fn found_row(s: &State, board: &FoundBoard) -> El {
    let open = s.connect.open.as_ref() == Some(&board.host_id);
    let host = board.host_id.clone();
    let address = board.url.strip_prefix("http://").unwrap_or(&board.url).to_owned();
    let head = ui::tap(format!("connect/found/{}", board.host_id), format!("Board {}", board.name))
        .expanded(open)
        .w_full()
        .min_h(44.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(text(board.name.clone()).font(type_::TITLE).color(theme::fg()).truncate())
                .child(text(address).font(type_::FAINT).color(theme::faint()).truncate()),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let opening = s.connect.open.as_ref() != Some(&host);
            s.connect.open = opening.then(|| host.clone());
            s.connect.pin = TextEdit::default();
            s.connect.error = None;
            if opening {
                tx.focus("connect/pin", false);
            }
        });
    let ask = || {
        let pin = ui::input("connect/pin", "PIN", "000 000", &s.connect.pin)
            .single_line()
            .font(TextStyle::new(22.0, 400.0).tracking(6.0))
            .align(rune::Align::Center)
            .input_mode(InputMode::Numeric)
            .max_len(7)
            .on_edit(|s: &mut State| &mut s.connect.pin)
            .on_submit(pair);
        let look = Look { busy: s.connect.busy == Some(Way::Found), disabled: pin_of(&s.connect.pin.text).is_none(), ..Look::default() };
        col()
            .w_full()
            .gap(8.0)
            .child(prose("On the board, open Settings → Network access, choose Pair a phone, and type the PIN it shows.", theme::muted()))
            .child(pin)
            .children(error(s, Way::Found))
            .child(ui::button("connect/pair", "Pair", Kind::Primary, look).on_press(pair))
    };
    let older = "This board is older and doesn't pair by PIN: copy its link from Settings → Network access on the board and paste it below.";
    let card = ui::card().key(format!("connect/board/{}", board.host_id)).child(head);
    let card = if open { card.border(1.0, theme::accent()) } else { card };
    card.children(open.then(|| if board.pairs { ask() } else { prose(older, theme::amber()) }))
}

fn field(label: &str, input: El) -> El {
    col().w_full().gap(6.0).child(text(label.to_owned()).font(type_::LABEL).color(theme::muted()).a11y_hidden()).child(input)
}

fn by_address(s: &State) -> Vec<El> {
    let c = &s.connect;
    let parsed = parse_board_link(&c.link.text).ok();
    let asks = parsed.as_ref().is_some_and(|l| l.token.is_empty());
    let pin = pin_of(&c.secret.text);
    let link = ui::input("connect/link", "Board link or address", "http://my-computer:7879", &c.link)
        .single_line()
        .input_mode(InputMode::Url)
        .autocapitalize(Autocapitalize::None)
        .autocorrect(false)
        .on_edit(|s: &mut State| &mut s.connect.link)
        .on_submit(go);
    let secret = || {
        let input = ui::input("connect/secret", "PIN or token", "The PIN the board shows, or empty if it hands out its token", &c.secret)
            .single_line()
            .autocapitalize(Autocapitalize::None)
            .autocorrect(false)
            .on_edit(|s: &mut State| &mut s.connect.secret)
            .on_submit(go);
        field("PIN or token", if c.secret.text.is_empty() || pin.is_some() { input } else { input.secure() })
    };
    let plain = "This address is plain HTTP: what the phone sends the board travels unencrypted. Use it only on a network you trust, such as your own Wi-Fi or Tailscale.";
    let title = if asks && pin.is_some() { "Pair" } else { "Connect" };
    let look = Look { busy: c.busy == Some(Way::Address), disabled: c.link.text.trim().is_empty(), ..Look::default() };
    let body = col()
        .key("connect/by-address")
        .w_full()
        .px(space::LG)
        .gap(14.0)
        .child(prose(
            "For a board on Tailscale, another network or another port: its address, then the PIN it shows in Settings → Network access. Its link from there (Reveal, then Copy), token and all, works too.",
            theme::muted(),
        ))
        .child(field("Board link or address", link))
        .children(asks.then(|| secret().key("connect/secret-field")))
        .children(parsed.filter(|l| insecure(&l.url)).map(|_| text(plain).key("connect/plain").font(type_::FAINT.lh(17.0)).color(theme::amber()).w_full().wrap()))
        .children(error(s, Way::Address))
        .child(ui::button("connect/go", title, Kind::Primary, look).on_press(go));
    vec![ui::section("connect/address", "Or type its address", None, None, None), body]
}
