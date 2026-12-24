//! The client against real servers of this worktree, with the fake agent. It takes a minute and needs `pnpm install`, so
//! it runs only when asked: `HUNTAWAY_CLIENT_TEST=1 cargo test -p huntaway-client --test board`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use huntaway_client::model::{Item, Session, Status};
use huntaway_client::{Board, BoardLink, Client, Door, Heard, Pending, Said, Search, ThreadView, Wake, Watch, connect};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(90);
/// More than the 300 items a thread opens with.
const LONG: usize = 310;

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../scripts/test-server.sh")
}

fn run(args: &[&str]) -> String {
    let out = Command::new(script()).args(args).output().expect("scripts/test-server.sh runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// A test server. Cranelift drops nothing when a test panics, so it is stopped by hand.
struct Server {
    link: BoardLink,
    dir: String,
    project: String,
}

impl Server {
    fn start(args: &[&str]) -> Self {
        let env = run(&[&["start"], args].concat());
        let get = |name: &str| env.lines().find_map(|l| l.strip_prefix(&format!("export HUNTAWAY_TEST_{name}="))).unwrap_or_default().to_owned();
        Self { link: BoardLink { url: get("URL"), token: get("TOKEN") }, dir: get("DATA_DIR"), project: get("PROJECT") }
    }
}

fn stop(dir: &str) {
    let _may_be_stopped = Command::new(script()).args(["stop", dir]).output();
}

/// Waits on the client's own wakes.
struct Wakes(Receiver<()>);

impl Wakes {
    fn new() -> (Wake, Self) {
        let (tx, rx) = channel();
        (Arc::new(move || tx.send(()).unwrap_or_default()), Self(rx))
    }

    fn until<T>(&self, what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look() {
                return found;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(self.0.recv_timeout(left).is_ok(), "waited too long for {what}");
        }
    }

    fn answer<T>(&self, what: &str, mut pending: Pending<T>) -> T {
        self.until(what, || pending.take()).unwrap_or_else(|e| panic!("{what}: {e:?}"))
    }
}

/// The answer of something that wakes nobody.
fn soon<T>(mut pending: Pending<T>) -> Result<T, huntaway_client::CallError> {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(answer) = pending.take() {
            return answer;
        }
        assert!(Instant::now() < end, "waited too long");
        std::thread::yield_now();
    }
}

fn has(view: &ThreadView, kind: &str, text: &str) -> bool {
    view.items.iter().any(|i: &Arc<Item>| i.kind_of == kind && i.text.contains(text))
}

fn new_task(client: &Client, wakes: &Wakes, host: &str, project: &str, text: &str) -> (String, Watch) {
    let task = json!({ "task": { "project_id": project, "title": "From the phone", "description": text, "use_worktree": false, "start": true } });
    let made = wakes.answer("a new task", client.call(host, "tasks.create", task));
    let id = made["id"].as_str().expect("the task's id").to_owned();
    let watch = client.watch(host, &id);
    (id, watch)
}

/// Types in the shell of `task`'s terminal, reads what it says, and ends it.
fn use_terminal(client: &Client, host: &str, task: &str) {
    let (wake, wakes) = Wakes::new();
    let of = json!({ "task_id": task, "tool": null });
    let door = || Door { method: "terminal.open", payload: of.clone(), path: "/api/terminal/", search: "?cols=90&rows=20".into() };
    let shell = client.channel(host, door(), wake);
    let mut heard = Vec::new();
    let mut until = |what: &str, text: &str| {
        wakes.until(what, || {
            while let Some(next) = shell.take() {
                match next {
                    Heard::Bytes(bytes) => heard.extend(bytes),
                    Heard::Closed { code, why } => heard.extend(format!("closed {code:?} {why}").bytes()),
                    Heard::Open | Heard::Text(_) => {}
                }
            }
            String::from_utf8_lossy(&heard).contains(text).then_some(())
        });
    };
    shell.say(Said::Text(json!({ "type": "resize", "cols": 90, "rows": 20 }).to_string()));
    shell.say(Said::Bytes(b"echo kia-ora-$((40+2))-$(tput cols)\r".to_vec()));
    until("the shell's answer", "kia-ora-42-90");
    soon(client.call(host, "terminal.kill", of.clone())).unwrap();
    until("the shell's end", "closed Some(1000) Session ended");
    let nowhere = Door { payload: json!({ "task_id": "nope", "tool": null }), ..door() };
    let (wake, wakes) = Wakes::new();
    let nowhere = client.channel(host, nowhere, wake);
    let end = wakes.until("the refusal", || nowhere.take());
    assert_eq!(end, Heard::Closed { code: None, why: "No task nope here.".into() });
}

#[test]
fn follows_a_real_board() {
    if std::env::var_os("HUNTAWAY_CLIENT_TEST").is_none() {
        eprintln!("skipped: HUNTAWAY_CLIENT_TEST isn't set");
        return;
    }
    let server = Server::start(&["--seed", "--demo", "--fake-claude"]);
    let other = Server::start(&["--seed", "--fake-claude"]);
    // A failure ends the process there and then, but says so first.
    let (dirs, say) = ([server.dir.clone(), other.dir.clone()], std::panic::take_hook());
    std::panic::set_hook(Box::new(move |why| {
        say(why);
        dirs.iter().for_each(|dir| stop(dir));
    }));
    follow(&server, &other);
    stop(&server.dir);
    stop(&other.dir);
}

fn follow(server: &Server, other: &Server) {
    let (wake, wakes) = Wakes::new();
    let client = Client::connect(server.link.clone(), wake);
    assert!(!client.board().loaded);

    let board = wakes.until("the demo board", || Some(client.board()).filter(|b| b.loaded && !b.tasks.is_empty()));
    let host = board.local_host_id.clone().unwrap();
    wakes.until("a live session", || (client.board().sessions.get(&host) == Some(&Session::Live)).then_some(()));
    let board = client.board();
    assert_eq!((board.hosts[0].name.as_str(), board.hosts[0].local, board.hosts[0].connected), ("test", true, true));
    assert!(board.projects.iter().any(|p| p.id == server.project && p.key == "TES"));
    assert!(board.projects.len() > 1 && board.profiles.len() > 1, "the demo's and the seed's");

    // More items than a window has: the board's tools take their time, so it goes on beside the rest.
    let calls = "fake-board-call list_projects {}\n".repeat(LONG);
    let (long_id, long) = new_task(&client, &wakes, &host, &server.project, &calls);

    // A reply written live, with an emoji that the agent's eight-unit pieces cut in two.
    let (task, watch) = new_task(&client, &wakes, &host, &server.project, "123 👋 Kia ora fake-subagent fake-ask-permission");
    let key = (host.clone(), task.clone());
    let prompt = wakes.until("the agent's prompt", || client.board().prompts.iter().find(|p| p.task_id == task).cloned());
    assert_eq!((prompt.tool_name.as_str(), prompt.host_id.as_str(), &prompt.input["command"]), ("Bash", host.as_str(), &json!("echo fake")));
    assert!(client.board().tasks[&key].running);
    wakes.until("the request in the thread", || watch.view().requests.iter().any(|r| r.resolution.is_none()).then_some(()));
    let answered = client.call(&host, "permissions.answer", json!({ "id": prompt.id, "answer": { "decision": "allow" } }));
    wakes.answer("the prompt's answer", answered);
    let mut previews = Vec::new();
    let view = wakes.until("the reply", || {
        let view = watch.view();
        previews.extend(view.preview.clone().filter(|p| previews.last() != Some(p)));
        has(&view, "assistant_message", "permission Bash: allow").then_some(view)
    });
    assert!(has(&view, "assistant_message", "👋 Kia ora"));
    assert!(previews.iter().any(|p| p.contains("Fake")), "{previews:?}");
    assert!(view.requests.iter().all(|r| r.resolution.as_ref().is_some_and(|r| r.outcome == "allow")));
    assert_eq!(view.preview, None);
    wakes.until("no prompts", || client.board().prompts.is_empty().then_some(()));

    // An optimistic change shows before its answer, and goes when it is refused.
    wakes.until("the agent to end", || (!client.board().tasks[&key].running).then_some(()));
    let was = client.board().tasks[&key].status;
    let mut refused = client.update_task(&host, &task, json!({ "status": "done", "title": "" }));
    let mut shown = false;
    let error = wakes.until("the refusal", || {
        shown |= client.board().tasks[&key].status == Status::Done;
        refused.take()
    });
    assert_eq!(error.unwrap_err().tag, "Invalid");
    assert!(shown);
    wakes.until("the old status", || (client.board().tasks[&key].status == was).then_some(()));
    wakes.answer("the move", client.update_task(&host, &task, json!({ "status": "done" })));
    assert_eq!(client.board().tasks[&key].status, Status::Done);
    let gone = soon(client.call(&host, "tasks.get", json!({ "id": "nope" }))).unwrap_err();
    assert_eq!((gone.tag.as_str(), gone.text.as_str()), ("NotFound", "No task nope here."));
    assert_eq!(soon(client.call(&host, "no.such", Value::Null)).unwrap_err().tag, "Unavailable");

    // Another host, relayed by the hub.
    let add = client.call_hub("hub.hosts.add", json!({ "url": other.link.url, "token": other.link.token }));
    let added = wakes.answer("the other host", add)["id"].as_str().unwrap().to_owned();
    wakes.until("the other host's board", || client.board().projects.iter().any(|p| p.id == other.project && p.host_id == added).then_some(()));
    let (there, relayed) = new_task(&client, &wakes, &added, &other.project, "Over there");
    wakes.until("a relayed reply", || has(&relayed.view(), "assistant_message", "Over there").then_some(()));
    use_terminal(&client, &host, &task);
    use_terminal(&client, &added, &there);
    let others = client.board().tasks.len();
    stop(&other.dir);
    wakes.until("the other host to go", || matches!(client.board().sessions.get(&added), Some(Session::Offline(_))).then_some(()));
    assert_eq!(client.board().tasks.len(), others, "its tasks stay");
    assert!(client.board().tasks.contains_key(&(added.clone(), there)));
    assert_eq!(client.board().sessions[&host], Session::Live);

    // Its last items, and then the older ones.
    wakes.until("the long turn", || has(&long.view(), "assistant_message", "Fake reply").then_some(()));
    let whole = long.view().items.len();
    assert!(whole > LONG && !long.view().older);
    drop(long);
    let (wake, fresh_wakes) = Wakes::new();
    let fresh = Client::connect(server.link.clone(), wake);
    let long = fresh.watch(&host, &long_id);
    let window = fresh_wakes.until("the window", || Some(long.view()).filter(|v| v.loaded));
    assert_eq!((window.items.len(), window.older), (300, true));
    long.load_older();
    let paged = fresh_wakes.until("the older items", || Some(long.view()).filter(|v| !v.older && !v.loading_older));
    assert_eq!(paged.items.len(), whole);
    assert_eq!(paged.items[0].kind_of, "user_message");
    let missing = fresh.watch(&host, "nope");
    let failed = fresh_wakes.until("the missing thread", || missing.view().failed.clone());
    assert_eq!(failed, "This task isn't on its host any more.");

    // A restart: calls wait for it and the thread goes on.
    let boot_items = watch.view().items.len();
    run(&["restart", &server.dir]);
    wakes.answer("a call across the restart", client.call(&host, "tasks.send", json!({ "id": task, "text": "Still there?" })));
    wakes.until("a reply after the restart", || has(&watch.view(), "assistant_message", "Still there?").then_some(()));
    assert!(watch.view().items.len() > boot_items);
    wakes.until("a live session again", || (client.board().sessions.get(&host) == Some(&Session::Live)).then_some(()));
    let before = client.board();
    wakes.answer("a call that changes nothing", client.call(&host, "host.info", Value::Null));
    let after = client.board();
    let same = Board { revision: before.revision, ..(*after).clone() } == *before;
    assert_eq!(same, after.revision == before.revision, "the revision goes up with a change, and only then");

    // Pairing, an open board, and what goes wrong.
    let bare = BoardLink { url: server.link.url.clone(), token: String::new() };
    let pairing = wakes.answer("a PIN", client.call_hub("hub.devices.startPairing", Value::Null));
    let pin = pairing["pin"].as_str().unwrap().to_owned();
    let wrong = if pin == "000000" { "000001" } else { "000000" };
    let refused = soon(connect(bare.clone(), Some(wrong.into()), "Phone".into())).unwrap_err();
    assert!(!refused.text.is_empty() && !refused.text.contains("didn't answer"), "{refused:?}");
    let paired = soon(connect(bare.clone(), Some(pin), "Phone".into())).unwrap();
    assert!(!paired.token.is_empty() && paired.token != server.link.token);
    let (wake, phone_wakes) = Wakes::new();
    let phone = Client::connect(paired, wake);
    phone_wakes.until("the paired phone's board", || phone.board().loaded.then_some(()));
    assert_eq!(soon(connect(bare.clone(), None, "Phone".into())).unwrap(), server.link);
    let (wake, stranger_wakes) = Wakes::new();
    let stranger = Client::connect(BoardLink { token: "wrong".into(), ..bare }, wake);
    stranger_wakes.until("the refusal", || stranger.board().sessions.values().any(|s| *s == Session::Unauthorized).then_some(()));
    let nobody = soon(connect(BoardLink { url: "http://127.0.0.1:9".into(), token: String::new() }, None, "Phone".into())).unwrap_err();
    assert!(nobody.text.starts_with("http://127.0.0.1:9 didn't answer."), "{nobody:?}");

    // Finding it on the network.
    let port = server.link.url.rsplit_once(':').unwrap().1.parse().unwrap();
    let (wake, search_wakes) = Wakes::new();
    let search = Search::start(port, vec!["127.0.0.1".into()], wake);
    let found = search_wakes.until("the search", || search.found().0.first().cloned());
    assert_eq!((found.url, found.name.as_str(), found.host_id, found.pairs), (server.link.url.clone(), "test", host, true));
    drop(search);

    // Dropping ends at once, whatever is in flight.
    let start = Instant::now();
    let mut left = client.call_hub("host.info", Value::Null);
    drop((client, watch, relayed, missing, long, fresh, phone, stranger));
    assert!(start.elapsed() < Duration::from_millis(500));
    let end = Instant::now() + PATIENCE;
    while left.take().is_none() {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
