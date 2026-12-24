//! What goes on beside a task's agent: commands in its background and the servers it left listening
//! (apps/web/src/components/task/thread/Background.tsx).

use huntaway_client::logic::board::epoch_ms;
use huntaway_client::logic::kanban::duration;
use huntaway_client::model::{BackgroundItem, Task, TaskServer};
use rune::{El, Icon, Tx, col, row, text};
use serde_json::json;

use crate::action::Action;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::{badges, icons, task, ui};

fn label(b: &BackgroundItem) -> String {
    let named = [&b.description, &b.command].into_iter().flatten().find(|s| !s.is_empty());
    named.cloned().unwrap_or_else(|| "a background command".into())
}

/// Whether the board at `url` runs on this computer.
fn is_here(url: &str) -> bool {
    ["localhost", "127.0.0.1", "[::1]"].contains(&host_of(url))
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest).split('/').next().unwrap_or_default();
    rest.rfind(']').map_or_else(|| rest.split(':').next().unwrap_or_default(), |end| &rest[..=end])
}

/// Where a server of the task is reached from this computer: `here` is the address of the board's.
pub fn address(server: &TaskServer, here: &str) -> String {
    let any = matches!(server.address.as_str(), "0.0.0.0" | "::");
    let host = host_of(here);
    let host = if any && !host.is_empty() && !is_here(here) { host } else { "localhost" };
    format!("http://{host}:{}", server.port)
}

fn small_button(key: String, title: &str, glyph: &'static Icon, busy: bool, help: &str) -> El {
    let ink = theme::muted();
    ui::tap(key, title)
        .h(22.0)
        .px(7.0)
        .gap(4.0)
        .radius(5.0)
        .border(1.0, theme::line())
        .hover(theme::hover())
        .busy(busy)
        .disabled(busy)
        .help(help.to_owned())
        .child(if busy { ui::spinner(10.0, ink) } else { ui::icon(glyph, 9.0, ink) })
        .child(text(title.to_owned()).font(type_::FAINT).color(ink))
}

fn line(key: String, glyph: &'static Icon, said: Vec<El>, help: String, does: Vec<El>) -> El {
    row()
        .key(key)
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::icon(glyph, 12.0, theme::muted()))
        .child(row().w(0.0).grow(1.0).gap(5.0).help(help).children(said))
        .children(does)
}

/// The strip over the composer.
pub fn banner(s: &State, t: &TaskRef, task: &Task) -> Option<El> {
    let work = task.background_work.as_ref().filter(|_| task.running);
    let shells: Vec<&BackgroundItem> = work.into_iter().flat_map(|w| &w.tasks).filter(|b| b.kind != "subagent").collect();
    if shells.is_empty() && task.servers.is_empty() {
        return None;
    }
    let now = s.task.of(t, "background");
    let (busy, off) = (now.is_some_and(Action::busy), s.task.doing.as_deref());
    let dim = |said: String| text(said).font(type_::SMALL).color(theme::faint());
    let idle = work
        .is_some_and(|w| w.idle)
        .then(|| dim("The agent has ended its turn: this goes on in the background, and your messages reach it at once.".into()).key("idle").w_full().wrap());
    let shells = shells.iter().enumerate().map(|(i, b)| {
        let what = label(b);
        let more = b.description.as_ref().filter(|d| b.command.as_ref() != Some(d));
        let help = [b.command.as_ref(), more].into_iter().flatten().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("\n");
        let since = b.since.as_deref().and_then(epoch_ms).map(|at| dim(format!("· running {}", duration((s.now - at).max(0)))));
        let said = vec![dim(if b.waited { "Waiting on:" } else { "Background:" }.into()), text(what).font(type_::SMALL).color(theme::fg()).shrink().truncate()];
        let id = b.id.clone().unwrap_or_else(|| i.to_string());
        let stop = b.id.clone().map(|id| {
            let (who, key) = (t.clone(), format!("background/stop/{id}"));
            let help = "Stop this background command. The agent keeps its conversation, and is told it stopped.";
            small_button(key.clone(), "Stop", &icons::SQUARE, busy && off == Some(key.as_str()), help).on_press(move |s: &mut State| {
                s.task.doing = Some(key.clone());
                task::act(s, &who, "background", "tasks.stopBackground", json!({ "id": who.id, "background_id": id }), |_, _| {});
            })
        });
        line(format!("shell/{id}"), &icons::MONITOR_PLAY, said.into_iter().chain(since).collect(), help, stop.into_iter().collect())
    });
    let here = s.link.url.as_str();
    let servers = task.servers.iter().map(|server| {
        let port = server.port;
        let url = address(server, here);
        let mut said = vec![text(format!("localhost:{port}")).font(type_::SMALL).color(theme::fg())];
        said.extend(server.detached.then(|| dim("· outlives its run".into())));
        said.extend(server.forwarded.is_some().then(|| dim("· Shared with tailcat".into())));
        said.push(dim(format!("· {}", server.command)).shrink().truncate());
        let help = format!("{}\nListening on {}:{port} (pid {})", server.command, server.address, server.pid);
        let open = badges::link(
            format!("server/open/{port}"),
            "Open".into(),
            &url,
            format!("Open {url}"),
            vec![ui::icon(&icons::EXTERNAL_LINK, 10.0, theme::accent()), text("Open").font(type_::FAINT).color(theme::accent())],
        );
        let away = s.board.local_host_id.as_deref() != Some(t.host.as_str()) || !is_here(here);
        let forward = away.then(|| {
            let (who, key) = (t.clone(), format!("server/forward/{port}"));
            let help = format!("Share this server with tailcat, so that it's localhost:{port} on this computer too, wherever the board's host is");
            small_button(key.clone(), "Forward port", &icons::CABLE, busy && off == Some(key.as_str()), &help).on_press(move |s: &mut State| {
                s.task.doing = Some(key.clone());
                task::act(s, &who, "background", "tasks.forwardServer", json!({ "id": who.id, "port": port }), move |s, answer| {
                    let share = answer.and_then(|a| Some(format!("tailcat forward {} {}", a["address"].as_str()?, a["port"].as_u64()?)));
                    s.task.shared = share.map(|command| (port, command));
                });
            })
        });
        let (who, key) = (t.clone(), format!("server/stop/{port}"));
        let help_stop = "Stop this server (its process group), not the agent";
        let stop = small_button(key.clone(), "Stop", &icons::SQUARE, busy && off == Some(key.as_str()), help_stop).on_press(move |s: &mut State| {
            s.task.doing = Some(key.clone());
            task::act(s, &who, "background", "tasks.stopServer", json!({ "id": who.id, "port": port }), |_, _| {});
        });
        let shared = s.task.shared.as_ref().filter(|(of, _)| *of == port && server.forwarded.is_some()).map(|(_, command)| {
            let copies = command.clone();
            let how = format!(
                "Run this on the computer to reach it from, with tailcat, then open localhost:{port} there. The address is a key to the server: keep it to \
                 yourself."
            );
            let copy = small_button(format!("server/copy/{port}"), "Copy", &icons::COPY, false, "Copy the command")
                .on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copies.clone()));
            let code = text(command.clone()).font(type_::KEY).color(theme::muted()).w(0.0).grow(1.0).truncate().help(command.clone());
            col().key("shared").w_full().pl(20.0).gap(4.0).child(dim(how).w_full().wrap()).child(row().w_full().items_center().gap(8.0).child(code).child(copy))
        });
        let does = std::iter::once(open).chain(forward).chain([stop]).collect();
        col().key(format!("server/{port}")).w_full().gap(6.0).child(line("line".into(), &icons::GLOBE, said, help, does)).children(shared)
    });
    let why = now.and_then(|a| a.error.as_deref()).map(|why| ui::error_text(&format!("That didn't work: {why}")).key("error"));
    let body = col().w_full().max_w(crate::thread::COLUMN).px(20.0).py(8.0).gap(6.0).children(idle).children(shells).children(servers).children(why);
    Some(col().key("background").w_full().items_center().child(ui::line()).child(body))
}
