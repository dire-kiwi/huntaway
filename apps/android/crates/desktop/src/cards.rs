//! What an agent asks that has a look of its own (apps/web/src/components/task/thread: approvalDetails.tsx,
//! workflowChange.tsx, SignInsCard.tsx, ConnectionCard.tsx, QuizCard.tsx, draftCards.tsx, SuggestionsCard.tsx).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use huntaway_client::logic::asked::{
    self, Approval, Connection, DONT_KNOW, Field, Gone, HINT, NewProject, Quiz, SignIns, Suggestion, What, Workflow, WorkflowChange,
};
use huntaway_client::logic::badges::plural;
use huntaway_client::logic::board::status_label;
use huntaway_client::logic::drafts::{Draft, Event, MAIL_FIELDS, Mail, draft, edited};
use huntaway_client::logic::modes::mode_label;
use huntaway_client::logic::steps::Node;
use huntaway_client::logic::thread::{asked_tool, held_todos};
use huntaway_client::logic::timeline::{answer_of, request_status};
use huntaway_client::model::{Item, Request, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, TextEdit, Tx, col, edit_access, el, row, text};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::action;
use crate::reads::Got;
use crate::requests::{Ask, Edge, always, answer_board, answers, rule, settled, small};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown, tools};

/// The card of a request that isn't a plain one.
pub fn view(ask: &Ask, width: f32) -> Option<El> {
    let r = ask.r;
    if let Some(it) = asked::approval(r) {
        return Some(approval(ask, &it));
    }
    if let Some(it) = asked::sign_ins(r) {
        return Some(sign_ins(ask, &it));
    }
    if let Some(it) = asked::connection(r) {
        return Some(connection(ask, &it));
    }
    if let Some(it) = asked::quiz(r) {
        return Some(quiz(ask, &it, width));
    }
    let drafts = r.kind_of == "permission" && ask.s.experiment("draft_cards");
    Some(match drafts.then(|| draft(&asked_tool(r), &r.input)).flatten()? {
        Draft::Mail(it) => mail(ask, &it),
        Draft::Event(it) => event(ask, &it),
    })
}

/// Changes with what these cards draw besides their request and its form.
pub fn version(ask: &Ask) -> u64 {
    let mut h = DefaultHasher::new();
    if ask.r.metadata.get("quiz").is_some()
        && let Some(q) = asked::quiz(ask.r).and_then(|q| marked(ask, &q))
    {
        q.hash(&mut h);
    }
    ask.s.experiment("draft_cards").hash(&mut h);
    h.finish()
}

fn plain(said: impl Into<String>, ink: Color) -> El {
    text(said.into()).font(TextStyle::new(13.0, 400.0)).color(ink)
}

fn words(said: impl Into<String>, ink: Color) -> El {
    text(said.into()).font(type_::SMALL).color(ink).w_full().wrap()
}

/// The surface that details stand on.
fn paper(ink: Color) -> El {
    col().w_full().padding(12.0).gap(6.0).radius(6.0).fill(theme::code_bg()).border(1.0, ink)
}

fn buttons(all: impl IntoIterator<Item = El>) -> El {
    row().key("buttons").w_full().flex_wrap().items_center().gap(8.0).mt(12.0).children(all)
}

// The board's own changes.

fn approval(ask: &Ask, it: &Approval) -> El {
    let Ask { t, r, form, .. } = *ask;
    let open = ask.stand.open;
    let ink = if open { theme::fg() } else { theme::muted() };
    let glyph = match &it.what {
        _ if it.deletes => &icons::TRASH_2,
        What::NewProject(_) => &icons::FOLDER_PLUS,
        What::Workflow(_) => &icons::WORKFLOW,
        _ => &icons::SHIELD_ALERT,
    };
    let subject = (!it.subject.is_empty()).then(|| text(it.subject.clone()).font(TextStyle::new(13.0, 600.0)).color(ink).shrink().truncate());
    let tail = (!it.tail.is_empty()).then(|| plain(it.tail.clone(), ink));
    let said = std::iter::once(plain(it.title.clone(), ink)).chain(subject).chain(tail).collect();
    let outcome = match request_status(r) {
        "allowed" if it.deletes => Some(("confirmed", theme::green())),
        "allowed" => Some(("approved", theme::green())),
        "denied" if it.deletes => Some(("kept", theme::red())),
        _ => settled(r),
    };
    let edge = if it.deletes { Edge::Danger } else { Edge::Alarm };
    let label = format!("{} {}", it.title, it.subject);
    let card = ask.frame(label.trim().to_owned(), edge).child(ask.head(glyph, said, outcome));
    let all = (open || form.unfolded).then(|| detail(it)).flatten();
    let has_more = !matches!(it.what, What::Automation);
    let short = it.summary.as_deref().filter(|s| all.is_none() && !s.is_empty()).map(|said| {
        let line = text(said.to_owned()).font(type_::SMALL).color(theme::muted()).w_full().truncate();
        if !has_more {
            return line.key("summary").mt(6.0);
        }
        let id = r.id.clone();
        ui::tap(ask.key("unfold"), said.to_owned())
            .w_full()
            .mt(6.0)
            .hover_brightness(1.4)
            .child(line)
            .on_press(move |s: &mut State| s.requests.form(&id).unfolded = true)
    });
    let card = card.children(all.map(|e| e.key("detail").mt(8.0))).children(short).children(rule(ask));
    if !open {
        return card;
    }
    let busy = form.busy();
    let (yes, no) = if it.deletes { ("Delete", "Keep it") } else { ("Approve", "Deny") };
    let go = Look { icon: Some(&icons::CHECK), busy, disabled: false };
    let yes = ui::button(ask.key("allow"), yes, if it.deletes { Kind::Danger } else { Kind::Primary }, go);
    let no = ui::button(ask.key("deny"), no, Kind::Secondary, Look { disabled: busy, ..Look::default() });
    card.child(buttons([yes.on_press(answers(t, r, json!({ "decision": "allow" }))), no.on_press(answers(t, r, json!({ "decision": "deny" })))]))
        .children(ask.error())
}

fn detail(it: &Approval) -> Option<El> {
    let reason = it.reason.as_ref().map(|why| words(why.clone(), theme::fg()).key("reason"));
    let body = match &it.what {
        What::Project(fields) => fields.iter().map(field).collect(),
        What::NewProject(new) => new_project(new),
        What::Task(gone) => deletion(gone),
        What::Workflow(change) => workflow(change),
        What::Automation => return None,
    };
    Some(col().w_full().gap(8.0).children(reason).children(body))
}

fn field(f: &Field) -> El {
    let asks = f.needs_approval.then(|| ui::tag("needs approval", theme::amber_ink(), theme::amber().alpha(0.12)));
    let name = row().w_full().items_center().gap(8.0).child(text(f.label.clone()).font(type_::SMALL).color(theme::muted())).children(asks);
    let change = if f.long {
        let block = |said: &str, ink| {
            let said = if said.is_empty() { "(empty)" } else { said };
            paper(ink).max_h(192.0).child(text(said.to_owned()).font(type_::TOOL_CODE).color(theme::tool()).w_full().wrap_anywhere().selectable(true))
        };
        col().w_full().gap(4.0).child(block(&f.from, theme::line())).child(block(&f.to, theme::status(Status::NeedsAttention).alpha(0.3)))
    } else {
        row()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(8.0)
            .child(text(f.from.clone()).font(type_::SMALL).color(theme::faint()).shrink().wrap_anywhere())
            .child(ui::icon(&icons::ARROW_RIGHT, 12.0, theme::faint()))
            .child(text(f.to.clone()).font(type_::SMALL).color(theme::fg()).shrink().wrap_anywhere())
    };
    col().key(f.label.clone()).w_full().gap(4.0).child(name).child(change)
}

fn new_project(new: &NewProject) -> Vec<El> {
    let line = |what: &'static str, said: Vec<El>| {
        let label = text(what).font(type_::SMALL).color(theme::faint()).w(110.0);
        row().key(what).w_full().items_start().gap(8.0).child(label).child(col().w(0.0).grow(1.0).gap(2.0).children(said))
    };
    let missing = match () {
        () if !new.exists => Some("Doesn't exist yet: it's created, as a git repository with a README."),
        () if !new.git => Some("Not a git repository."),
        () => None,
    };
    let folder = text(new.repo_path.clone()).font(type_::KEY).color(theme::fg()).w_full().wrap_anywhere().selectable(true);
    let fact = |said: String| words(said, theme::fg());
    let facts = paper(theme::line())
        .child(line("Folder", std::iter::once(folder).chain(missing.map(|m| words(m, theme::amber_ink()))).collect()))
        .child(line("Name", vec![fact(format!("{}  {}", new.project.name, new.project.key))]))
        .child(line("Board", vec![fact(new.board.clone())]))
        .child(line("Permission mode", vec![fact(format!("{} (the host's default)", mode_label(&new.permission_mode)))]));
    let means = "Its tasks' agents work in this folder, and can read and change what's in it. Agents can start them straight away, with that permission mode.";
    vec![facts.key("facts"), words(means, theme::muted()).key("means")]
}

fn deletion(gone: &Gone) -> Vec<El> {
    let status = serde_json::from_value::<Status>(gone.status.as_str().into()).ok().map(|s| ui::tag(status_label(s), theme::muted(), theme::hover()));
    let what = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(text(gone.key.clone()).font(type_::KEY).color(theme::faint()))
        .child(text(gone.title.clone()).font(type_::BODY).color(theme::fg()).w(0.0).grow(1.0).wrap())
        .children(status);
    let means = "This stops any running agent, deletes the thread, and removes its worktree, discarding any uncommitted changes.";
    let means = format!("{means}{}", if gone.running { " Its agent is running now." } else { "" });
    let branch = gone.branch.as_ref().map(|b| {
        let end = if gone.delete_branch { "is deleted too." } else { "is kept." };
        words(format!("The branch {b} {end}"), theme::muted()).key("branch")
    });
    [paper(theme::red().alpha(0.3)).key("gone").child(what), words(means, theme::muted()).key("means")].into_iter().chain(branch).collect()
}

/// The glyph of a step and its colour (`KIND_STYLE` in the web's workflows).
pub fn step_look(kind: &str) -> (&'static Icon, Color) {
    match kind {
        "trigger" => (&icons::PLAY, theme::green()),
        "condition" => (&icons::GIT_FORK, theme::amber()),
        "agent" => (&icons::BOT, theme::accent()),
        "send_to_task" => (&icons::SEND, theme::status(Status::InProgress)),
        "open_pr" => (&icons::GIT_PULL_REQUEST, theme::green()),
        "split" => (&icons::SPLIT, theme::status(Status::InReview)),
        "column" => (&icons::COLUMNS_3, theme::green()),
        "text" => (&icons::TYPE, theme::amber()),
        "task" => (&icons::CLIPBOARD_LIST, theme::amber()),
        "project_prompt" => (&icons::SCROLL_TEXT, theme::amber()),
        "compose" => (&icons::BRACES, theme::amber()),
        "join" => (&icons::ROWS_3, theme::amber()),
        _ => (&icons::TOGGLE_LEFT, theme::amber()),
    }
}

fn steps(w: &Workflow, quiet: bool) -> El {
    let ink = if quiet { theme::muted() } else { theme::fg() };
    let head = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(text(w.name.clone()).font(TextStyle::new(12.5, 600.0)).color(ink))
        .children((!w.enabled).then(|| ui::tag("Off", theme::muted(), theme::hover())))
        .child(text(w.graph.said()).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate());
    let step = |n: &Node| {
        let (glyph, tone) = step_look(&n.kind);
        let title = row()
            .w_full()
            .items_center()
            .gap(6.0)
            .child(ui::icon(glyph, 12.0, tone))
            .child(text(n.title()).font(TextStyle::new(12.5, 500.0)).color(ink))
            .child(text(format!("· {}", n.about(&w.graph))).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate());
        let runs = (n.kind == "agent").then(|| {
            let config = w.configs.iter().find(|c| c.node == n.id).map_or_else(
                || "The task's config".to_owned(),
                |c| {
                    let which = match c.agent.as_str() {
                        "codex" => " (Codex)",
                        "acp" => " (ACP)",
                        _ => "",
                    };
                    format!("{}{which}", c.name)
                },
            );
            let more = [
                n.model.clone().filter(|m| !m.is_empty()),
                n.effort.as_ref().filter(|e| !e.is_empty()).map(|e| format!("{e} effort")),
                (!n.skills.is_empty()).then(|| format!("skills: {}", n.skills.join(", "))),
            ];
            text(more.into_iter().flatten().fold(config, |all, m| format!("{all} · {m}"))).font(type_::FAINT).color(theme::faint()).w_full().wrap()
        });
        let own = [("agent", &n.prompt), ("send_to_task", &n.message)].into_iter().find(|(kind, said)| *kind == n.kind && !said.trim().is_empty());
        let own = own.map(|(_, said)| words(said.clone(), theme::muted()).selectable(true));
        let out: Vec<String> = w.graph.edges.iter().filter(|e| e.from == n.id).map(|e| format!("{} → {}", n.port(&e.port), w.graph.title_of(&e.to))).collect();
        let out = (!out.is_empty()).then(|| text(out.join("; ")).font(type_::FAINT).color(theme::faint()).w_full().wrap());
        let under = col().w_full().pl(18.0).gap(2.0).children(runs).children(own).children(out);
        col().key(n.id.clone()).w_full().gap(2.0).child(title).child(under)
    };
    col().w_full().gap(8.0).child(head).children(w.graph.nodes.iter().map(step))
}

fn workflow(change: &WorkflowChange) -> Vec<El> {
    let updates = change.op == "update";
    let before = change.before.as_ref().filter(|_| updates);
    let changes = change.changes.as_deref().filter(|_| before.is_some()).unwrap_or_default();
    let lines = before.into_iter().flat_map(|before| changes.iter().map(move |what| (before, what))).map(|(before, what)| {
        let said = match what.as_str() {
            "name" => format!("Name: {} → {}", before.name, change.workflow.name),
            "graph" => "Steps".to_owned(),
            "enabled" => format!("On: {}", if change.workflow.enabled { "Turns it on" } else { "Turns it off" }),
            other => other.to_owned(),
        };
        words(said, theme::fg()).key(format!("change/{what}"))
    });
    let edge = if change.op == "delete" { theme::red().alpha(0.3) } else { theme::status(Status::NeedsAttention).alpha(0.3) };
    let title = |said: &str| text(said.to_owned()).font(type_::FAINT).color(theme::faint());
    let now = paper(edge).key("now").children(updates.then(|| title("As it would be:"))).child(steps(&change.workflow, false));
    let old = before.filter(|_| changes.iter().any(|c| c == "graph"));
    let old = old.map(|before| paper(theme::line()).key("before").child(title("As it is now:")).child(steps(before, true)));
    let means = match change.op.as_str() {
        "create" => Some("Its agent steps run in threads of their own on the project's tasks, and it can send the tasks' agents messages and move the tasks."),
        "delete" => Some("Its runs stop, and their output goes from the tasks' tabs."),
        _ => None,
    };
    lines.chain([now]).chain(old).chain(means.map(|m| words(m, theme::muted()).key("means"))).collect()
}

// Sign-ins and connections.

fn sign_ins(ask: &Ask, it: &SignIns) -> El {
    let Ask { t, r, form, .. } = *ask;
    let open = ask.stand.open;
    let ink = if open { theme::fg() } else { theme::muted() };
    let title = if open { format!("{} asks to bring your sign-ins into", ask.asker) } else { "Sign-ins for".into() };
    let said = vec![plain(title, ink), text(it.space.clone()).font(TextStyle::new(13.0, 600.0)).color(ink).shrink().truncate()];
    let outcome = match request_status(r) {
        "allowed" => Some(("brought", theme::green())),
        "denied" => Some(("not brought", theme::red())),
        _ => settled(r),
    };
    let ticked = form.ticked.clone().unwrap_or_else(|| it.ticked.clone());
    let about = format!(
        "From {} ({}) on this host: cookies and local storage, not saved passwords. Anything that controls the Space can use them.",
        it.browser, it.profile
    );
    let sites = it.offered.iter().filter(|o| open || it.ticked.contains(&o.name)).map(|o| {
        let on = ticked.contains(&o.name);
        let count = format!("{}{}", plural(o.cookies as usize, "cookie"), if o.storage > 0 { format!(" · {} storage", o.storage) } else { String::new() });
        let identity = o.identity.then(|| {
            ui::tag("identity", theme::amber_ink(), theme::amber().alpha(0.12))
                .help("An identity provider: bringing it can hand over the account it signs you into.")
        });
        let shape = |e: El| {
            e.w_full()
                .h(30.0)
                .items_center()
                .gap(10.0)
                .px(12.0)
                .children(open.then(|| ui::check_mark(on)))
                .child(text(o.name.clone()).font(type_::SMALL).color(theme::fg()).shrink().truncate())
                .children(identity)
                .child(rune::spacer())
                .child(text(count).font(type_::FAINT).color(theme::faint()))
        };
        if !open {
            return shape(row().key(o.name.clone()));
        }
        let id = r.id.clone();
        let mut next: Vec<String> = ticked.iter().filter(|x| **x != o.name).cloned().collect();
        next.extend((!on).then(|| o.name.clone()));
        shape(ui::tap(ask.key(&format!("site/{}", o.name)), o.name.clone())).role("checkbox").a11y_selected(on).hover(theme::hover()).on_press(
            move |s: &mut State| {
                s.requests.form(&id).ticked = Some(next.clone());
            },
        )
    });
    let list = col().key("sites").w_full().mt(8.0).radius(6.0).fill(theme::panel2()).border(1.0, theme::line()).children(sites);
    let missing = (!it.not_found.is_empty()).then(|| words(format!("Not in this profile: {}", it.not_found.join(", ")), theme::faint()).key("missing").mt(6.0));
    let card = ask.frame(format!("Sign-ins for {}", it.space), Edge::Alarm).child(ask.head(&icons::KEY_ROUND, said, outcome));
    let card = card.child(words(about, theme::muted()).key("about").mt(6.0)).child(list).children(missing).children(rule(ask));
    if !open {
        return card;
    }
    let input = asked::with_fields(&r.input, [("sites".to_owned(), json!(ticked))]);
    let busy = form.busy();
    let bring = Look { icon: Some(&icons::CHECK), busy, disabled: ticked.is_empty() };
    card.child(buttons([
        ui::button(ask.key("allow"), &format!("Bring {}", plural(ticked.len(), "site")), Kind::Primary, bring).on_press(answers(
            t,
            r,
            json!({ "decision": "allow", "input": input }),
        )),
        ui::button(ask.key("deny"), "Deny", Kind::Danger, Look { disabled: busy, ..Look::default() }).on_press(answers(t, r, json!({ "decision": "deny" }))),
    ]))
    .children(ask.error())
}

/// Calls something about a request's connection.
fn about_connection(s: &mut State, t: &TaskRef, r: &Request, method: &'static str, doing: &str) {
    let form = s.requests.form(&r.id);
    if form.busy() {
        return;
    }
    form.doing = Some(doing.to_owned());
    let (at, id) = (r.id.clone(), r.id.clone());
    let payload = json!({ "task_id": t.id, "request_id": r.id });
    action::run(
        s,
        &t.host,
        method,
        payload,
        move |s| &mut s.requests.form(&at).action,
        move |s, answer, _| {
            if method != "threads.checkConnection" {
                return;
            }
            s.requests.form(&id).checked = answer.map(|a| (a["connected"] == true, a["problem"].as_str().map(str::to_owned)));
        },
    );
}

/// Looks again whether what an assistant asks for is connected.
pub fn check_connection(s: &mut State, t: &TaskRef, r: &Request) {
    about_connection(s, t, r, "threads.checkConnection", "check");
}

fn connection(ask: &Ask, it: &Connection) -> El {
    let Ask { t, r, form, .. } = *ask;
    let open = ask.stand.open;
    let title = format!("The assistant {} to connect {}", if open { "asks" } else { "asked" }, it.name);
    let outcome = match it.status.as_str() {
        _ if open => None,
        "connected" => Some(("connected", theme::green())),
        "skipped" => Some(("skipped", theme::faint())),
        "replied" => Some(("answered in the thread", theme::faint())),
        _ => Some(("not answered", theme::faint())),
    };
    let ink = if open { theme::fg() } else { theme::muted() };
    let account = (it.status == "connected").then(|| words(format!("Connected as {}", it.account.as_deref().unwrap_or("?")), theme::muted()).key("account"));
    let card = ask.frame(format!("Connect {}", it.name), Edge::Bar).child(ask.head(&icons::PLUG_ZAP, vec![small(title, theme::faint())], outcome));
    let card = card
        .child(text(format!("Connect {}", it.name)).key("what").font(TextStyle::new(13.5, 600.0)).color(ink).mt(8.0))
        .children((!it.reason.is_empty()).then(|| words(it.reason.clone(), theme::muted()).key("reason").mt(4.0)))
        .children(account);
    if !open {
        return card;
    }
    let problem = form.checked.as_ref().map_or(it.problem.as_ref(), |(_, why)| why.as_ref());
    let busy = |what: &str| form.busy() && form.doing.as_deref() == Some(what);
    let press = |what: &'static str, title: &str, kind, method: &'static str, help: String| {
        let (t, r) = (t.clone(), r.clone());
        let look = Look { icon: None, busy: busy(what), disabled: form.busy() };
        ui::button(ask.key(what), title, kind, look).help(help).on_press(move |s: &mut State| about_connection(s, &t, &r, method, what))
    };
    let still = if form.checked.as_ref().is_some_and(|(there, _)| !there) { "Still not connected. " } else { "" };
    let watches = format!("{still}The board also looks every 30 seconds while this is open, and tells the assistant to carry on once it's connected.");
    let (to, asks) = (t.clone(), r.clone());
    let sets_up = Look { icon: Some(&icons::SETTINGS), busy: false, disabled: form.busy() };
    let sets_up = ui::button(ask.key("setup"), &format!("Set up {}", it.name), Kind::Primary, sets_up);
    card.children(problem.map(|why| words(why.clone(), theme::amber_ink()).key("problem").mt(6.0)))
        .child(buttons([
            sets_up.on_press(move |s: &mut State| crate::google::open(s, &to, &asks)),
            press("check", "Check again", Kind::Secondary, "threads.checkConnection", format!("Look again whether {} is connected", it.name)),
            press("skip", "Skip", Kind::Ghost, "threads.skipConnection", format!("The assistant carries on without {}", it.name)),
        ]))
        .child(words(watches, theme::faint()).key("watches").mt(8.0))
        .children(ask.error())
}

// A learning subject's questions.

/// A question as its subject has it, once it is marked.
#[derive(Clone, Debug, Default, Deserialize, Hash)]
#[serde(default)]
pub struct Marked {
    pub id: String,
    pub mark: Option<String>,
    pub hinted: bool,
    pub feedback: Option<String>,
    pub expected: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Subject {
    questions: Vec<Marked>,
}

fn marked(ask: &Ask, q: &Quiz) -> Option<Marked> {
    if ask.stand.open || request_status(ask.r) != "answered" || q.asked_hint(ask.r) {
        return None;
    }
    let of: Got<Subject> = ask.s.read_as(&ask.t.host, "learning.subject", json!({ "id": q.subject_id }), Some(Duration::from_secs(10)));
    of.is()?.questions.iter().find(|m| m.id == q.question_id).filter(|m| m.mark.as_deref().is_some_and(|m| m != "unanswered")).cloned()
}

/// What a mark is called, and its colour.
pub fn mark_said(m: &Marked) -> (&'static str, Color) {
    match m.mark.as_deref().unwrap_or_default() {
        "correct" if m.hinted => ("correct, with a hint", theme::green()),
        "correct" => ("correct", theme::green()),
        "partly" => ("partly right", theme::amber()),
        "wrong" => ("wrong", theme::red()),
        _ => ("not answered", theme::faint()),
    }
}

/// What was said of an answer, and the one that was looked for once it is unfolded.
pub fn feedback(m: &Marked, code: bool, language: Option<&str>, width: f32) -> Vec<El> {
    let said = m.feedback.as_deref().filter(|f| !f.is_empty()).map(|f| markdown::view(f, width, false).key("feedback").mt(8.0));
    let expected = m.expected.as_deref().filter(|e| !e.is_empty()).map(|e| {
        let e = if code && !e.contains("```") { format!("```{}\n{e}\n```", language.unwrap_or_default()) } else { e.to_owned() };
        let title = text("The answer it expected").font(type_::FAINT).color(theme::faint());
        paper(theme::line()).key("expected").mt(8.0).child(title).child(markdown::view(&e, width - 24.0, false))
    });
    said.into_iter().chain(expected).collect()
}

fn quiz(ask: &Ask, q: &Quiz, width: f32) -> El {
    let Ask { t, r, form, .. } = *ask;
    let (open, code, inner) = (ask.stand.open, q.is_code(), width - 24.0);
    let mark = marked(ask, q);
    let outcome = mark.as_ref().map(mark_said).or_else(|| q.status_said(r, open).map(|said| (said, theme::faint())));
    let about = match () {
        () if q.last => Some(ui::tag("Final task", theme::accent(), theme::accent().alpha(0.12))),
        () if q.objectives.is_empty() => None,
        () => Some(small(format!("· {}", q.objectives.join(", ")), theme::faint()).help("The objectives it tests").shrink().truncate()),
    };
    let ink = if open { theme::fg() } else { theme::muted() };
    let said = [text(format!("Q{}", q.number)).font(TextStyle::new(12.0, 600.0)).color(ink), small(format!("· {}", q.kind_said()), theme::faint())];
    let head = ask.head(&icons::GRADUATION_CAP, said.into_iter().chain(about).collect(), outcome);
    let hint = q.hint.as_deref().map(|h| {
        let mark = ui::icon(&icons::LIGHTBULB, 14.0, theme::amber());
        let said = markdown::view(h, inner - 46.0, false);
        row().key("hint").w_full().mt(8.0).gap(8.0).px(12.0).py(8.0).radius(6.0).fill(theme::amber().alpha(0.07)).child(mark).child(said.w(0.0).grow(1.0))
    });
    let card = ask.frame(format!("Question {}", q.number), Edge::Bar).child(head);
    let card = card.child(col().key("prompt").w_full().mt(8.0).child(markdown::view(&q.prompt, inner, false))).children(hint);
    if !open {
        let given = answer_of(r, 0).join("\n");
        let mine = match () {
            () if given.is_empty() || q.asked_hint(r) => None,
            () if given == DONT_KNOW => Some(words("I don't know.", theme::muted())),
            () => {
                let label = text("Your answer").font(type_::FAINT).color(theme::faint());
                let said = if code { tools::code(&given, false) } else { words(given, theme::fg()).selectable(true) };
                Some(col().w_full().gap(4.0).child(label).child(said))
            }
        };
        let said = mark.iter().flat_map(|m| feedback(m, code, q.language.as_deref(), inner));
        return card.children(mine.map(|e| e.key("mine").mt(8.0))).children(said).children(ask.error());
    }
    let busy = form.busy();
    let picked = form.picked(0).first().cloned();
    let field = if let Some(options) = &q.options {
        let one = |o: &String| {
            let on = picked.as_ref() == Some(o);
            let (id, label) = (r.id.clone(), o.clone());
            ui::tap(ask.key(&format!("option/{o}")), o.clone())
                .role("radio")
                .a11y_selected(on)
                .disabled(busy)
                .px(12.0)
                .py(4.0)
                .max_w_full()
                .radius(14.0)
                .fill(if on { theme::accent().alpha(0.15) } else { theme::raised() })
                .border(1.0, if on { theme::accent() } else { theme::line() })
                .hover_brightness(1.2)
                .child(text(o.clone()).font(type_::BODY).color(if on { theme::fg() } else { theme::muted() }).shrink().wrap())
                .on_press(move |s: &mut State| s.requests.form(&id).set_picked(0, if on { Vec::new() } else { vec![label.clone()] }))
        };
        row().w_full().flex_wrap().gap(8.0).role("radiogroup").label(format!("Q{}'s options", q.number)).children(options.iter().map(one))
    } else {
        let start = TextEdit::new(q.starter.clone().unwrap_or_default());
        let (id, starter) = (r.id.clone(), q.starter.clone().unwrap_or_default());
        let what = if code { "Your code" } else { "Your answer" };
        let (sender, asked, card_) = (t.clone(), r.clone(), q.clone());
        let keys = move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
            match k.key {
                Key::Enter if k.mods.cmd => answer_quiz(s, &sender, &asked, &card_),
                Key::Tab if card_.is_code() && !k.mods.cmd && !k.mods.alt => {
                    indent(s.requests.form(&asked.id).typed_or(0, card_.starter.as_deref().unwrap_or_default()), k.mods.shift);
                }
                _ => return false,
            }
            true
        };
        let edit = form.typed_at(0).unwrap_or(&start);
        let lines = edit.text.lines().count() as f32;
        let field = ui::input(ask.key("answer"), what, what, edit)
            .min_h(if code { (lines + 1.0).clamp(6.0, 18.0) * 19.0 + 16.0 } else { 74.0 })
            .on_edit(edit_access(move |s: &mut State| s.requests.form(&id).typed_or(0, &starter)));
        let field = if code { field.font(type_::TOOL_CODE) } else { field };
        col().w_full().on_key_preview(keys).child(field)
    };
    let (sender, asked, card_) = (t.clone(), r.clone(), q.clone());
    let off = Look { disabled: busy, ..Look::default() };
    let says = |what: &str, title: &str, kind, look, choice: &'static str, help: &str| {
        let (t, r) = (t.clone(), r.clone());
        ui::button(ask.key(what), title, kind, look).help(help.to_owned()).on_press(move |s: &mut State| answer_board(s, &t, &r, vec![choice.to_owned()], None))
    };
    let ready = answer_said(form, q).is_some();
    let send = ui::button(ask.key("send"), "Answer", Kind::Primary, Look { icon: Some(&icons::SEND), busy, disabled: !ready })
        .help("Send your answer (Ctrl+Enter)")
        .on_press(move |s: &mut State| answer_quiz(s, &sender, &asked, &card_));
    let hint = Look { icon: Some(&icons::LIGHTBULB), ..off };
    card.child(field.key("field").mt(12.0))
        .child(buttons([
            send,
            says("hint", "Hint", Kind::Secondary, hint, HINT, "The agent gives a hint; a right answer then counts as hinted"),
            says("dont-know", DONT_KNOW, Kind::Ghost, off, DONT_KNOW, "The agent explains, and asks it again later"),
        ]))
        .children(ask.error())
}

/// Tab in code: two spaces, before each line that is picked.
fn indent(edit: &mut TextEdit, back: bool) {
    let (from, to) = (edit.anchor.min(edit.focus), edit.anchor.max(edit.focus));
    if from == to && !back {
        return edit.insert("  ");
    }
    let start = edit.text[..from].rfind('\n').map_or(0, |at| at + 1);
    let shifted: Vec<String> = edit.text[start..to]
        .split('\n')
        .map(|line| match () {
            () if !back => format!("  {line}"),
            () => line.strip_prefix("  ").or_else(|| line.strip_prefix(' ')).or_else(|| line.strip_prefix('\t')).unwrap_or(line).to_owned(),
        })
        .collect();
    let shifted = shifted.join("\n");
    if shifted != edit.text[start..to] {
        edit.set_selection(start, to);
        edit.insert(&shifted);
        edit.set_selection(start, start + shifted.len());
    }
}

/// The answer that is written or picked: a choice, or own words.
fn answer_said(form: &crate::requests::Form, q: &Quiz) -> Option<(Vec<String>, Option<String>)> {
    if q.options.is_some() {
        return form.picked(0).first().map(|o| (vec![o.clone()], None));
    }
    let said = form.typed_at(0).map(|e| e.text.as_str()).filter(|t| !t.trim().is_empty() && Some(*t) != q.starter.as_deref())?;
    Some((Vec::new(), Some(if q.is_code() { said.to_owned() } else { said.trim().to_owned() })))
}

fn answer_quiz(s: &mut State, t: &TaskRef, r: &Request, q: &Quiz) {
    if let Some((choices, said)) = answer_said(s.requests.form(&r.id), q) {
        answer_board(s, t, r, choices, said);
    }
}

// Mails and events.

/// The card around a draft: `pane` is all of it, which one that is settled folds away under `summary`.
fn drafted(
    ask: &Ask,
    (glyph, heading): (&'static Icon, String),
    (label, allowed): (&str, &'static str),
    summary: String,
    pane: El,
    note: Option<&str>,
    does: Vec<El>,
) -> El {
    let Ask { r, form, .. } = *ask;
    let open = ask.stand.open;
    let outcome = match request_status(r) {
        "allowed" => Some((allowed, theme::green())),
        "denied" => Some(("discarded", theme::red())),
        "skipped" => Some(("not sent", theme::red())),
        _ => settled(r),
    };
    let ink = if open { theme::fg() } else { theme::muted() };
    let card = ask.frame(label.to_owned(), Edge::Alarm).child(ask.head(glyph, vec![plain(heading, ink)], outcome));
    let fold = (!open).then(|| {
        let id = r.id.clone();
        ui::tap(ask.key("unfold"), summary.clone())
            .expanded(form.unfolded)
            .w_full()
            .mt(6.0)
            .gap(4.0)
            .hover_brightness(1.4)
            .child(ui::icon(if form.unfolded { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
            .child(text(summary).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).truncate())
            .on_press(move |s: &mut State| s.requests.form(&id).unfolded ^= true)
    });
    let note = note.map(|said| words(said.to_owned(), theme::muted()).key("note").mt(6.0));
    let card = card.children(fold).children((open || form.unfolded).then(|| pane.key("pane").mt(8.0))).children(note).children(rule(ask));
    if open { card.child(buttons(does)).children(ask.error()) } else { card }
}

fn fact(label: &str, said: String, ink: Color) -> El {
    let label = text(label.to_owned()).font(TextStyle::new(11.5, 400.0)).color(theme::faint()).w(56.0);
    row().w_full().items_start().gap(8.0).child(label).child(text(said).font(type_::SMALL).color(ink).w(0.0).grow(1.0).wrap().selectable(true))
}

fn mail(ask: &Ask, m: &Mail) -> El {
    let Ask { t, r, form, .. } = *ask;
    let open = ask.stand.open;
    let writes = form.mail.as_ref().filter(|_| open);
    let [to, cc, bcc, subject, body] = &m.fields;
    let head = if let Some(edits) = writes {
        let field = |i: usize| {
            let id = r.id.clone();
            let label = text(MAIL_FIELDS[i].1).font(TextStyle::new(11.5, 400.0)).color(theme::faint()).w(56.0);
            let field = ui::input(ask.key(MAIL_FIELDS[i].0), MAIL_FIELDS[i].1, "", &edits[i])
                .single_line()
                .on_edit_opt(move |s: &mut State| Some(&mut s.requests.form(&id).mail.as_mut()?[i]));
            row().key(MAIL_FIELDS[i].0).w_full().items_center().gap(8.0).child(label).child(field.w(0.0).grow(1.0))
        };
        (0..4).map(field).collect()
    } else {
        let nobody = if m.thread { "(the thread's sender)" } else { "(nobody)" };
        let bare = if m.forward { "Fwd: (its subject)" } else { "(none)" };
        let one = |label, said: &str, or: &str| {
            if said.is_empty() { fact(label, or.to_owned(), theme::faint()) } else { fact(label, said.to_owned(), theme::fg()) }
        };
        let forwards = if body.is_empty() { "Forwards a message" } else { "Forwards a message, with this note above it" };
        std::iter::once(one("To", to, nobody))
            .chain((!cc.is_empty()).then(|| one("Cc", cc, "")))
            .chain((!bcc.is_empty()).then(|| one("Bcc", bcc, "")))
            .chain([one("Subject", subject, bare)])
            .chain(m.thread.then(|| fact("", "A reply in its thread".into(), theme::faint())))
            .chain(m.forward.then(|| fact("", forwards.into(), theme::faint())))
            .collect::<Vec<_>>()
    };
    let said = if let Some(edits) = writes {
        let id = r.id.clone();
        let label = if m.html { "Body (HTML)" } else { "Body" };
        let field =
            ui::input(ask.key("body"), label, "", &edits[4]).min_h(110.0).on_edit_opt(move |s: &mut State| Some(&mut s.requests.form(&id).mail.as_mut()?[4]));
        let markup = m.html.then(|| words("The body is HTML: you're editing its markup.", theme::faint()));
        col().w_full().gap(4.0).child(if m.html { field.font(type_::TOOL_CODE) } else { field }).children(markup)
    } else if body.is_empty() {
        words("(no body)", theme::faint())
    } else {
        let shown = if m.html { TextEdit::from_html(body).text.clone() } else { body.clone() };
        text(shown).font(type_::BODY).color(theme::fg()).w_full().wrap().selectable(true)
    };
    let attached = (!m.attachments.is_empty()).then(|| {
        let names = text(m.attachments.join(", ")).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).wrap();
        row().key("attached").w_full().gap(6.0).child(ui::icon(&icons::PAPERCLIP, 12.0, theme::faint())).child(names)
    });
    let pane =
        paper(theme::line()).child(col().key("head").w_full().gap(4.0).children(head)).child(ui::line().key("rule")).child(said.key("body")).children(attached);
    let input = writes.and_then(|edits| edited(&r.input, m, &edits.each_ref().map(|e| e.text.clone())));
    let decides = |decision: &str| match &input {
        Some(input) => json!({ "decision": decision, "input": input }),
        None => json!({ "decision": decision }),
    };
    let busy = form.busy();
    let off = Look { disabled: busy, ..Look::default() };
    let go = format!("{}{}", if m.draft { "Save draft" } else { "Send" }, if input.is_some() { " as edited" } else { "" });
    let own_claude = !matches!(ask.asker, "Codex" | "The agent");
    let edit = own_claude.then(|| {
        let id = r.id.clone();
        if form.mail.is_some() {
            let undo = ui::button(ask.key("undo"), "Undo edits", Kind::Ghost, off).help("Put the mail back as the agent wrote it");
            return undo.on_press(move |s: &mut State| s.requests.form(&id).mail = None);
        }
        let fields = m.fields.clone();
        ui::button(ask.key("edit"), "Edit", Kind::Secondary, Look { icon: Some(&icons::PENCIL), ..off })
            .on_press(move |s: &mut State| s.requests.form(&id).mail = Some(fields.each_ref().map(|f| TextEdit::new(f.clone()))))
    });
    let does = std::iter::once(ui::button(ask.key("allow"), &go, Kind::Primary, Look { icon: Some(&icons::SEND), busy, disabled: false }).on_press(answers(
        t,
        r,
        decides("allow"),
    )))
    .chain(edit)
    .chain(always(ask, decides("allow_always")))
    .chain([ui::button(ask.key("deny"), "Discard", Kind::Danger, off).on_press(answers(t, r, json!({ "decision": "deny" })))])
    .collect();
    let edited = r.metadata.get("edited") == Some(&Value::Bool(true));
    let note = match () {
        () if open && input.is_some() => Some("Edited: it goes as you see it here."),
        () if open || !edited => None,
        () if request_status(r) != "allowed" => Some("Allowed as you edited it."),
        () if m.draft => Some("Saved as you edited it."),
        () => Some("Sent as you edited it."),
    };
    let heading = match (open, m.draft) {
        (true, true) => format!("{} wants to save a draft", ask.asker),
        (true, false) => format!("{} wants to send a mail", ask.asker),
        (false, true) => "A draft".into(),
        (false, false) => "A mail".into(),
    };
    let names = if m.draft { ("Draft mail", "saved") } else { ("Mail to send", "sent") };
    let summary = format!("To {}{}", if to.is_empty() { "(nobody)" } else { to }, if subject.is_empty() { String::new() } else { format!(" · {subject}") });
    drafted(ask, (&icons::MAIL, heading), names, summary, pane, note, does)
}

fn event(ask: &Ask, e: &Event) -> El {
    let Ask { t, r, form, .. } = *ask;
    let changes = (!e.creates).then(|| {
        let listed = match e.changes.as_slice() {
            [] => "Changes the event".to_owned(),
            [one] => format!("Changes {one}"),
            [most @ .., last] => format!("Changes {} and {last}", most.join(", ")),
        };
        let of = e.event.as_ref().filter(|_| e.title.is_empty()).map_or_else(String::new, |id| format!(" of event {id}"));
        words(format!("{listed}{of}{}", if e.changes.is_empty() { "." } else { ", to:" }), theme::muted()).key("changes")
    });
    let line = |glyph: &'static Icon, what: &str, said: String| {
        let words = text(said).font(type_::SMALL).color(theme::fg()).w(0.0).grow(1.0).wrap().selectable(true);
        row().key(what.to_owned()).w_full().items_start().gap(8.0).child(ui::icon(glyph, 12.0, theme::faint()).help(what.to_owned())).child(words)
    };
    let shows = (e.creates || !e.changes.is_empty()).then(|| {
        let some = |said: &str| Some(said.to_owned()).filter(|s| !s.is_empty());
        let facts = [
            (&icons::CLOCK, "When", some(&e.when)),
            (&icons::USERS, "Attendees", some(&e.attendees.join(", "))),
            (&icons::MAP_PIN, "Where", some(&e.location)),
            (&icons::VIDEO, "Video call", e.meet.then(|| "Google Meet".to_owned())),
            (&icons::REPEAT, "Repeats", some(&e.recurrence.join(", "))),
        ];
        let title = some(&e.title).map(|said| text(said).key("title").font(TextStyle::new(13.5, 600.0)).color(theme::fg()).w_full().wrap());
        let facts = facts.into_iter().filter_map(|(glyph, what, said)| Some(line(glyph, what, said?)));
        paper(theme::line()).key("event").children(title).children(facts).children(some(&e.description).map(|d| words(d, theme::muted()).key("description")))
    });
    let pane = col().w_full().gap(6.0).children(changes).children(shows);
    let busy = form.busy();
    let go = if e.creates { "Add the event" } else { "Change the event" };
    let does = std::iter::once(ui::button(ask.key("allow"), go, Kind::Primary, Look { icon: Some(&icons::CHECK), busy, disabled: false }).on_press(answers(
        t,
        r,
        json!({ "decision": "allow" }),
    )))
    .chain(always(ask, json!({ "decision": "allow_always" })))
    .chain([ui::button(ask.key("deny"), "Discard", Kind::Danger, Look { disabled: busy, ..Look::default() }).on_press(answers(
        t,
        r,
        json!({ "decision": "deny" }),
    ))])
    .collect();
    let heading = match (ask.stand.open, e.creates) {
        (true, true) => format!("{} wants to add an event", ask.asker),
        (true, false) => format!("{} wants to change an event", ask.asker),
        (false, true) => "An event".into(),
        (false, false) => "A change to an event".into(),
    };
    let names = if e.creates { ("Event to add", "added") } else { ("Event to change", "changed") };
    let title = if e.title.is_empty() { "(untitled)" } else { &e.title };
    let summary = if e.when.is_empty() { title.to_owned() } else { format!("{title} · {}", e.when) };
    let glyph = if e.creates { &icons::CALENDAR_PLUS } else { &icons::CALENDAR_CLOCK };
    drafted(ask, (glyph, heading), names, summary, pane, None, does)
}

// What an assistant would do with some tasks.

fn row_key(it: &Item, index: usize) -> String {
    format!("{}/{index}", it.id)
}

/// Changes with everything the suggestions of `it` draw besides it.
pub fn suggestions_version(s: &State, t: &TaskRef, it: &Item) -> u64 {
    let mut h = DefaultHasher::new();
    for (i, one) in asked::suggestions(it).unwrap_or_default().suggestions.iter().enumerate() {
        s.requests.of(&row_key(it, i)).hash(&mut h);
        if let Some(task) = s.task(&of(t, one)) {
            (&task.title, task.status as u8).hash(&mut h);
        }
    }
    h.finish()
}

fn of(t: &TaskRef, one: &Suggestion) -> TaskRef {
    TaskRef { host: t.host.clone(), id: one.task_id.clone() }
}

pub fn suggestions(s: &State, t: &TaskRef, it: &Arc<Item>) -> El {
    let all = asked::suggestions(it).unwrap_or_default();
    let left = all.suggestions.iter().filter(|x| x.outcome.is_none()).count();
    let open = left > 0;
    let attention = theme::status(Status::NeedsAttention);
    let body = col().w_full().padding(12.0).role("group").label(all.title.clone()).radius(8.0).border(1.0, theme::line());
    let body = if open {
        body.fill(theme::panel()).clip_rounded(8.0).child(el().key("bar").pin(Some(0.0), Some(0.0), None, Some(0.0)).w(3.0).fill(attention))
    } else {
        body.fill(theme::panel().alpha(0.6))
    };
    let count = all.suggestions.len();
    let what = format!("The assistant suggests what to do with {}", if count == 1 { "a task".into() } else { format!("{count} tasks") });
    let (chip, ink) = if open { (format!("{left} to go"), theme::faint()) } else { ("all done".into(), theme::green()) };
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::icon(&icons::LIST_CHECKS, 14.0, if open { attention } else { theme::faint() }))
        .child(small(what, theme::faint()).w(0.0).grow(1.0))
        .child(ui::tag(&chip, ink, ink.alpha(0.1)));
    let title = text(all.title).key("title").font(TextStyle::new(13.5, 600.0)).color(if open { theme::fg() } else { theme::muted() }).w_full().wrap().mt(4.0);
    body.child(head).child(title).children(all.suggestions.iter().enumerate().map(|(i, one)| suggestion(s, t, it, i, one)))
}

fn suggestion(s: &State, t: &TaskRef, it: &Arc<Item>, i: usize, one: &Suggestion) -> El {
    let (at, key) = (of(t, one), row_key(it, i));
    let task = s.task(&at);
    let nothing = crate::requests::Form::default();
    let form = s.requests.of(&key).unwrap_or(&nothing);
    let over = one.outcome.as_ref();
    let chip = one.done().map(|said| {
        let when = over.and_then(|o| o.remind_at.as_deref()).map(|at| format!("{said} for {}", s.zone.day_time(at)));
        let ink = if over.is_some_and(|o| o.choice == "keep") { theme::faint() } else { theme::green() };
        ui::tag(&when.unwrap_or_else(|| said.to_owned()), ink, ink.alpha(0.1))
    });
    let go = at.clone();
    let open = ui::tap(format!("{key}/open"), one.key.clone())
        .hover_brightness(1.4)
        .help("Open the task")
        .child(text(one.key.clone()).font(type_::KEY).color(theme::muted()))
        .on_press(move |s: &mut State| s.open_task(go.clone()));
    let name = task.map_or_else(|| one.title.clone(), |t| t.title.clone());
    let line = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(open)
        .child(text(name).font(type_::BODY).color(if over.is_some() { theme::muted() } else { theme::fg() }).shrink().truncate())
        .children(task.map(|t| text(status_label(t.status)).font(type_::FAINT).color(theme::faint())))
        .child(rune::spacer())
        .children(chip);
    let message = one.message.as_ref().filter(|m| over.is_none() && !m.is_empty());
    let message = message
        .map(|m| row().key("message").w_full().pl(10.0).border_sides([0.0, 0.0, 0.0, 2.0], theme::line_strong()).child(words(m.clone(), theme::muted())));
    let choices = over.is_none().then(|| {
        let busy = form.busy();
        let button = |choice: &str, kind| {
            let look = Look { icon: None, busy: busy && form.doing.as_deref() == Some(choice), disabled: busy };
            let title = match form.sure.as_deref() {
                Some(asked) if asked == choice => sure(task.map(|t| &**t), choice),
                Some(asked) if asked == unmerged(choice) => "Its work isn't merged. Move it anyway?".into(),
                _ => one.label(choice),
            };
            let (t, it, choice) = (t.clone(), it.clone(), choice.to_owned());
            ui::button(format!("{key}/{choice}"), &title, kind, look).on_press(move |s: &mut State| pick(s, &t, &it, i, &choice))
        };
        let actions = one.actions.iter().enumerate().map(|(n, choice)| {
            let kind = match n {
                _ if choice == "delete" => Kind::Danger,
                0 => Kind::Primary,
                _ => Kind::Secondary,
            };
            let e = button(choice, kind);
            if n == 0 { e.help("What the assistant recommends") } else { e }
        });
        row().key("choices").w_full().flex_wrap().gap(8.0).mt(4.0).children(actions).child(button("keep", Kind::Ghost))
    });
    col()
        .key(key.clone())
        .w_full()
        .gap(4.0)
        .py(8.0)
        .border_sides([if i == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0], theme::line())
        .child(line)
        .child(words(one.reason.clone(), theme::muted()))
        .children(message)
        .children(choices)
        .children(s.requests.error(&key))
}

/// Where a choice moves the task, if it does.
fn moves_to(choice: &str) -> Option<Status> {
    match choice {
        "done" | "wont_fix" => Some(Status::Done),
        "merge" => Some(Status::ReadyForMerge),
        "backlog" => Some(Status::Backlog),
        _ => None,
    }
}

/// What a choice is remembered as while its task's unmerged work is asked about.
fn unmerged(choice: &str) -> String {
    format!("{choice}/unmerged")
}

fn left_of(task: Option<&Task>, choice: &str) -> usize {
    task.zip(moves_to(choice)).map_or(0, |(t, to)| held_todos(t, to).len())
}

/// What a button asks before it does what can't be taken back or leaves something undone.
fn sure(task: Option<&Task>, choice: &str) -> String {
    match left_of(task, choice) {
        _ if choice == "delete" => "Really delete?".into(),
        1 => "One of its todos isn't done. Move it anyway?".into(),
        n => format!("{n} of its todos aren't done. Move it anyway?"),
    }
}

fn pick(s: &mut State, t: &TaskRef, it: &Arc<Item>, i: usize, choice: &str) {
    let key = row_key(it, i);
    let Some(at) = asked::suggestions(it).and_then(|all| all.suggestions.get(i).map(|one| of(t, one))) else { return };
    let form = s.requests.form(&key);
    if form.busy() {
        return;
    }
    // Its unmerged work is asked about last, once the rest is meant.
    let knows = form.sure.as_deref() == Some(&unmerged(choice));
    let is_sure = form.sure.as_deref() == Some(choice);
    form.doing = Some(choice.to_owned());
    let task = s.task(&at).cloned();
    let asks = choice == "delete" || left_of(task.as_deref(), choice) > 0;
    if asks && !is_sure && !knows {
        s.requests.form(&key).sure = Some(choice.to_owned());
        return;
    }
    let could_merge = |t: &Arc<Task>| t.kind == "task" && t.project_id.is_some() && t.task_type.is_none() && t.status != Status::Done;
    if choice != "done" || knows || !task.as_ref().is_some_and(could_merge) {
        return act(s, t, it, i, choice);
    }
    // Whether its work is merged is the host's to say.
    let (t, it, choice, slot, again) = (t.clone(), it.clone(), choice.to_owned(), key.clone(), key);
    action::run(
        s,
        &at.host,
        "tasks.unmerged",
        json!({ "id": at.id }),
        move |s| &mut s.requests.form(&slot).action,
        move |s, answer, _| {
            if answer.is_some_and(|a| a["unmerged"] == true) {
                s.requests.form(&again).sure = Some(unmerged(&choice));
            } else {
                act(s, &t, &it, i, &choice);
            }
        },
    );
}

fn act(s: &mut State, t: &TaskRef, it: &Item, index: usize, choice: &str) {
    let key = row_key(it, index);
    s.requests.form(&key).sure = None;
    let task = asked::suggestions(it).and_then(|all| s.task(&of(t, all.suggestions.get(index)?)));
    let anyway = left_of(task.map(|t| &**t), choice) > 0;
    let mut payload = json!({ "task_id": t.id, "item_id": it.id, "index": index, "choice": choice });
    if anyway {
        payload["todos_override"] = true.into();
    }
    action::run(s, &t.host, "threads.actOnSuggestion", payload, move |s| &mut s.requests.form(&key).action, |_, _, _| {});
}
