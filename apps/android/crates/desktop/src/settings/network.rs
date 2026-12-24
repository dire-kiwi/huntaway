//! The board from elsewhere: its address, and the phones that are paired with it (`NetworkPanel` of
//! apps/web/src/components/settings/panels.tsx).

use std::time::Duration;

use huntaway_client::logic::board::epoch_ms;
use huntaway_client::logic::kanban::time_ago;
use rune::tok::TextStyle;
use rune::{El, Tx, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Heading, Tab, boxed, entry_line, faint, group, help, panel as page};
use crate::action::{self, Action};
use crate::page::Page;
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Pairing {
    pin: String,
    expires_at: String,
    tries_left: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Device {
    id: String,
    name: String,
    created_at: String,
    last_used_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Devices {
    devices: Vec<Device>,
    pairing: Option<Pairing>,
}

#[derive(Default)]
pub struct Ui {
    action: Action,
    reveals: bool,
}

fn act(s: &mut State, method: &'static str, payload: Value) {
    let Some(host) = s.board.local_host_id.clone().filter(|_| !s.settings.network.action.busy()) else { return };
    action::run(s, &host, method, payload, |s| &mut s.settings.network.action, |s, _, _| s.reread(&["hub.devices.list"]));
}

fn devices(s: &State) -> Got<Devices> {
    let host = s.board.local_host_id.clone().unwrap_or_default();
    let pairs = matches!(s.read(&host, "hub.devices.list", Value::Null, None).value(), Some(v) if !v["pairing"].is_null());
    s.read_as(&host, "hub.devices.list", Value::Null, pairs.then_some(Duration::from_secs(2)))
}

/// A PIN is shown, whose time runs out second by second.
pub fn counts_down(s: &State) -> bool {
    s.page == Page::Settings(Tab::Network) && s.board.local_host_id.is_some() && devices(s).is().is_some_and(|d| d.pairing.is_some())
}

/// The board's address as the network has it, and the same without its token.
fn address(s: &State, hostname: &str) -> (String, String) {
    let link = s.link.url.trim_end_matches('/');
    let (scheme, rest) = link.split_once("://").unwrap_or(("http", link));
    let at = rest.split('/').next().unwrap_or(rest);
    let port = at.rsplit_once(':').map(|(_, port)| port).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let port = port.unwrap_or(if scheme == "https" { "443" } else { "80" });
    let base = format!("http://{hostname}:{port}/?token=");
    (format!("{base}{}", s.link.token), format!("{base}••••••••"))
}

fn url(s: &State) -> El {
    let host = s.board.local_host_id.clone().unwrap_or_default();
    let name = s.read(&host, "host.info", Value::Null, None).value().and_then(|v| v["hostname"].as_str()).map(str::to_owned);
    let title = row().items_center().gap(6.0).child(text("This board's URL").font(type_::SMALL).color(theme::muted())).child(help(
        "This board's URL",
        "The server listens on all interfaces by default (--host / HUNTAWAY_HOST to change). Whoever has the token can do anything on the board, including running agents: share it only over a trusted network such as a VPN or Tailscale.",
    ));
    let reveals = s.settings.network.reveals;
    let (whole, hidden) = name.map(|name| address(s, &name)).unwrap_or_default();
    let shown = text(if reveals { whole.clone() } else { hidden }).font(form::MONO).color(theme::fg()).truncate().selectable(true).w(0.0).grow(1.0);
    let field = row()
        .key("network/url")
        .label("This board's URL")
        .w(0.0)
        .grow(1.0)
        .h(32.0)
        .px(10.0)
        .items_center()
        .radius(8.0)
        .fill(theme::panel2())
        .border(1.0, theme::line());
    let look = Look { disabled: whole.is_empty(), ..Look::default() };
    let line = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(field.child(shown))
        .child(
            ui::button("network/reveal", if reveals { "Hide" } else { "Reveal" }, Kind::Secondary, look)
                .on_press(|s: &mut State| s.settings.network.reveals = !s.settings.network.reveals),
        )
        .child(ui::button("network/copy", "Copy", Kind::Secondary, look).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(whole.clone())));
    rune::col().key("url").w_full().gap(6.0).child(title).child(line)
}

fn pin(s: &State, p: &Pairing) -> El {
    let left = epoch_ms(&p.expires_at).map_or(0, |at| (at - s.now).max(0) / 1000);
    let shown = if p.pin.len() == 6 { format!("{} {}", &p.pin[..3], &p.pin[3..]) } else { p.pin.clone() };
    let tries = if p.tries_left == 1 { "try" } else { "tries" };
    let said = format!("Good for {}:{:02} and one phone · {} wrong {tries} left", left / 60, left % 60, p.tries_left);
    let look = Look { disabled: s.settings.network.action.busy(), ..Look::default() };
    let foot = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(faint(said).w(0.0).grow(1.0))
        .child(ui::button("devices/new-pin", "New PIN", Kind::Secondary, look).on_press(|s: &mut State| act(s, "hub.devices.startPairing", Value::Null)))
        .child(ui::button("devices/stop", "Stop pairing", Kind::Ghost, look).on_press(|s: &mut State| act(s, "hub.devices.stopPairing", Value::Null)));
    form::section("pairing")
        .child(text("In the Huntaway app, pick this board and type the PIN:").font(type_::NAV).color(theme::muted()))
        .child(text(shown).key("pin").label("Pairing PIN").font(TextStyle::new(28.0, 600.0).mono()).color(theme::fg()).selectable(true))
        .child(foot)
}

fn phones(s: &State) -> El {
    let look = Look { disabled: s.settings.network.action.busy(), ..Look::default() };
    let mut body = Vec::new();
    match devices(s) {
        Got::Asking => body.push(ui::spinner(14.0, theme::faint())),
        Got::Refused(why) => body.push(ui::error_text(&why).key("read")),
        Got::Is(all) => {
            body.push(match &all.pairing {
                Some(p) => pin(s, p),
                None => {
                    let look = Look { icon: Some(&icons::SMARTPHONE), ..look };
                    let pair = ui::button("devices/pair", "Pair a phone", Kind::Secondary, look)
                        .on_press(|s: &mut State| act(s, "hub.devices.startPairing", Value::Null));
                    row().key("pair").child(pair).child(spacer())
                }
            });
            let line = |d: &Device| {
                let used = d.last_used_at.as_ref().map_or_else(String::new, |at| format!(" · used {}", time_ago(at, s.now)));
                let id = d.id.clone();
                let gone = ui::button(format!("devices/{}/unpair", d.id), "Unpair", Kind::Danger, look)
                    .on_press(move |s: &mut State| act(s, "hub.devices.revoke", json!({ "id": id })));
                let name = row()
                    .gap(8.0)
                    .items_center()
                    .child(ui::icon(&icons::SMARTPHONE, 14.0, theme::muted()))
                    .child(text(d.name.clone()).font(type_::NAV).color(theme::fg()));
                entry_line(d.id.clone(), name, Some(faint(format!("paired {}{used}", time_ago(&d.created_at, s.now)))), vec![gone])
            };
            if !all.devices.is_empty() {
                body.push(boxed("devices", all.devices.iter().map(line).collect()));
            }
        }
    }
    body.extend(s.settings.network.action.error.as_deref().map(|why| ui::error_text(why).key("refused")));
    let said = "The Huntaway phone app finds this board on the same network and pairs with it by a PIN shown here. A paired phone sees the board and works its tasks (answers prompts, sends messages, starts and stops them) on this host and every host it links, but can't change settings, open terminals or link hosts. A PIN is good for 5 minutes, one phone and 5 wrong tries. Unpair a phone to cut it off at once.";
    group("Phones", Some(said), body)
}

pub fn panel(s: &State) -> El {
    let about = "Open the board from another machine. The token in its URL grants full control, so share it only over a trusted network.";
    page(Heading { title: "Network access", about: about.into(), ..Heading::default() }, vec![url(s), phones(s)])
}
