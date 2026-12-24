//! Finding a board and pairing with it: a search of the network, or an address typed or pasted.

use huntaway_client::logic::connect::{BOARD_PORT, insecure, parse_board_link, pin_of};
use huntaway_client::{BoardLink, FoundBoard, Search};
use rune::tok::TextStyle;
use rune::{El, TextEdit, Tx, col, row, spacer, text};

use crate::local::{self, Offer};
use crate::state::{Phase, State};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

/// Which of the two ways is being tried, and so where its spinner and its error go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Found,
    Address,
}

#[derive(Default)]
pub struct Ui {
    search: Option<Search>,
    pub found: Vec<FoundBoard>,
    /// The board of this computer, which needs no PIN.
    pub here: Option<Offer>,
    pub looking: bool,
    /// The host of the found board whose PIN is asked for.
    pub open: Option<String>,
    pub pin: TextEdit,
    pub link: TextEdit,
    pub secret: TextEdit,
    busy: Option<Way>,
    pub error: Option<(Way, String)>,
}

/// Starts the screen, with a search.
pub fn enter(s: &mut State) {
    s.phase = Phase::Connect;
    s.connect = Ui { here: local::offer(s), ..Ui::default() };
    look(s);
}

fn look(s: &mut State) {
    s.connect.found.clear();
    s.connect.looking = s.launched;
    if s.launched {
        s.connect.search = Some(Search::start(BOARD_PORT, vec!["127.0.0.1".into()], s.wake()));
    }
}

/// Takes what the search has found. True when it is something new. The search ends with the screen.
pub fn poll(s: &mut State) -> bool {
    if s.phase != Phase::Connect {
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
    s.when(huntaway_client::connect(link, pin, "Huntaway for desktop".into()), move |s, answer, tx| match answer {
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

pub fn view(s: &State) -> El {
    let title = row()
        .items_center()
        .gap(12.0)
        .child(ui::icon(&crate::icons::HUNTAWAY, 32.0, theme::accent()))
        .child(text("Connect a board").role("heading").font(TextStyle::new(20.0, 600.0)).color(theme::fg()));
    let here = s.connect.here.iter().flat_map(|offer| [local::offered(offer), ui::line().key("connect/here-line")]);
    let body = col().w(460.0).max_w_full().gap(18.0).py(64.0).child(title).children(here);
    let body = body.child(on_this_network(s)).child(ui::line()).child(by_address(s));
    ui::scroller("connect/scroll").h_full().items_center().px(20.0).child(body)
}

fn error(s: &State, way: Way) -> Option<El> {
    s.connect.error.as_ref().filter(|(at, _)| *at == way).map(|(_, why)| ui::error_text(why).key("connect/error"))
}

fn on_this_network(s: &State) -> El {
    let c = &s.connect;
    let right = if c.looking {
        ui::spinner(14.0, theme::faint()).key("connect/looking")
    } else {
        ui::button("connect/again", "Look again", Kind::Ghost, Look::default()).on_press(look)
    };
    let title = text("Boards on this network").role("heading").font(type_::TITLE).color(theme::fg());
    let none = if c.looking { "Looking on this computer and its network…" } else { "No board answered on this computer or its network." };
    col()
        .key("connect/network")
        .w_full()
        .gap(8.0)
        .child(row().key("head").w_full().h(28.0).items_center().child(title).child(spacer()).child(right))
        .children(c.found.iter().map(|board| found_row(s, board)))
        .children(c.found.is_empty().then(|| ui::prose(none).key("none")))
}

fn found_row(s: &State, board: &FoundBoard) -> El {
    let open = s.connect.open.as_ref() == Some(&board.host_id);
    let host = board.host_id.clone();
    let address = board.url.strip_prefix("http://").unwrap_or(&board.url).to_owned();
    let head = ui::tap(format!("connect/found/{}", board.host_id), format!("Board {}", board.name))
        .expanded(open)
        .w_full()
        .gap(10.0)
        .px(12.0)
        .h(44.0)
        .radius(8.0)
        .hover(theme::hover())
        .child(text(board.name.clone()).font(type_::TITLE).color(theme::fg()).w(0.0).grow(1.0).truncate())
        .child(text(address).font(type_::KEY).color(theme::faint()))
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
            .font(TextStyle::new(18.0, 400.0).tracking(4.0))
            .max_len(7)
            .on_edit(|s: &mut State| &mut s.connect.pin)
            .on_submit(pair);
        let look = Look { busy: s.connect.busy == Some(Way::Found), disabled: pin_of(&s.connect.pin.text).is_none(), ..Look::default() };
        col()
            .key("ask")
            .w_full()
            .px(12.0)
            .pb(12.0)
            .gap(8.0)
            .child(ui::prose("On the board, open Settings → Network access, choose Pair a phone, and type the PIN it shows."))
            .child(pin)
            .children(error(s, Way::Found))
            .child(ui::button("connect/pair", "Pair", Kind::Primary, look).on_press(pair))
    };
    let older = "This board is older and doesn't pair by PIN: copy its link from Settings → Network access on the board and paste it below.";
    let body = open.then(|| if board.pairs { ask() } else { ui::prose(older).key("ask").px(12.0).pb(12.0) });
    col()
        .key(format!("connect/board/{}", board.host_id))
        .w_full()
        .radius(8.0)
        .fill(theme::panel2())
        .border(1.0, if open { theme::accent() } else { theme::line() })
        .child(head)
        .children(body)
}

fn field(label: &str, input: El) -> El {
    col().w_full().gap(6.0).child(text(label.to_owned()).font(TextStyle::new(12.0, 500.0)).color(theme::muted()).a11y_hidden()).child(input)
}

fn by_address(s: &State) -> El {
    let c = &s.connect;
    let parsed = parse_board_link(&c.link.text).ok();
    let asks = parsed.as_ref().is_some_and(|l| l.token.is_empty());
    let pin = pin_of(&c.secret.text);
    let link = ui::input("connect/link", "Board link or address", "http://my-computer:7879", &c.link)
        .single_line()
        .on_edit(|s: &mut State| &mut s.connect.link)
        .on_submit(go);
    let secret = || {
        let input = ui::input("connect/secret", "PIN or token", "The PIN the board shows, or empty if it hands out its token", &c.secret)
            .single_line()
            .on_edit(|s: &mut State| &mut s.connect.secret)
            .on_submit(go);
        field("PIN or token", if c.secret.text.is_empty() || pin.is_some() { input } else { input.secure() })
    };
    let plain = "This address is plain HTTP: what this app sends the board travels unencrypted. Use it only on a network you trust.";
    let title = if asks && pin.is_some() { "Pair" } else { "Connect" };
    let look = Look { busy: c.busy == Some(Way::Address), disabled: c.link.text.trim().is_empty(), ..Look::default() };
    col()
        .key("connect/by-address")
        .w_full()
        .gap(12.0)
        .child(text("Or type its address").role("heading").font(type_::TITLE).color(theme::fg()))
        .child(ui::prose("Its address, then the PIN it shows in Settings → Network access. Its link from there (Reveal, then Copy), token and all, works too."))
        .child(field("Board link or address", link))
        .children(asks.then(|| secret().key("connect/secret-field")))
        .children(parsed.filter(|l| insecure(&l.url)).map(|_| ui::prose(plain).key("connect/plain").font(type_::SMALL).color(theme::amber())))
        .children(error(s, Way::Address))
        .child(ui::button("connect/go", title, Kind::Primary, look).on_press(go))
}
