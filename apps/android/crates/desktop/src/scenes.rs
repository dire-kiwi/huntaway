//! Named states for `--scene` and for the tests: a board that needs no server.
//!
//! Each scene sets the state up as a person would have left it. Add yours to [`SCENES`]; start from [`board`].

use std::sync::Arc;

use huntaway_client::logic::board::iso;
use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::query::Query;
use huntaway_client::{Board, BoardLink, FoundBoard, ThreadView, model};
use rune::TextEdit;
use serde_json::{Value, json};

use crate::board::{Asked, Move};
use crate::connect::Way;
use crate::dialogs::{self, Ask};
use crate::local::said::Step;
use crate::page::Page;
use crate::pick::Pick;
use crate::prefs::View;
use crate::state::{Look, Over, Phase, State, TaskRef, Top};
use crate::task::{Renames, Tab};
use crate::{projects, thread};

/// The clock every scene shows.
pub(crate) const NOW: i64 = 1_795_000_000_000;
/// The scenes' own computer, the one the hub runs on, and another.
pub(crate) const STUDIO: &str = "studio";
pub(crate) const LAPTOP: &str = "laptop";
/// The task whose thread has a line of every kind.
pub(crate) const TASK: &str = "t-177";

/// A scene's name, and what sets it up.
pub(crate) type Scene = (&'static str, fn(&mut State));

pub(crate) const SCENES: &[Scene] = &[
    ("starting", |_| {}),
    ("connect", connect),
    ("connect-here", |s| {
        connect(s);
        s.connect.here = Some(crate::local::pretend_offer());
    }),
    ("local-starting", |s| {
        let more = "1.2 GB of 3.1 GB, so that it can go back if the new version is no good";
        crate::local::pretend(s, Some(Step { what: "Backing up the database".into(), more: Some(more.into()), part: Some(0.4) }));
    }),
    ("local-failed", |s| crate::local::pretend(s, None)),
    ("welcome", |s| {
        board(s);
        let b = Arc::make_mut(&mut s.board);
        (b.profiles, b.projects, b.tasks) = Default::default();
        b.revision += 1;
    }),
    ("welcome-no-agents", |s| {
        board(s);
        let b = Arc::make_mut(&mut s.board);
        (b.profiles, b.projects, b.tasks) = Default::default();
        b.hosts.retain(|h| h.local);
        b.hosts[0].agents = Some(false);
        b.revision += 1;
    }),
    ("rehearsal", |s| {
        board(s);
        let b = Arc::make_mut(&mut s.board);
        let host = b.hosts.iter_mut().find(|h| h.local).unwrap();
        host.read_only = true;
        host.rehearsal = Some(model::Rehearsal { from: "~/.local/share/issue-agent".into(), imported_at: iso(NOW - 3_600_000) });
        b.revision += 1;
    }),
    ("connect-looking", |s| {
        connect(s);
        s.connect.found.clear();
        s.connect.looking = true;
    }),
    ("connect-pin", |s| {
        connect(s);
        s.connect.open = Some(STUDIO.into());
        s.connect.pin = TextEdit::new("123 45");
        s.connect.error = Some((Way::Found, "That PIN is wrong or has run out. Look at the board for a new one.".into()));
    }),
    ("connect-address", |s| {
        connect(s);
        s.connect.found.clear();
        s.connect.link = TextEdit::new("http://my-computer:7879");
    }),
    ("board", board),
    ("board-light", |s| {
        board(s);
        s.look = Look::Light;
    }),
    ("board-project", |s| {
        board(s);
        s.picked = Some(Scope::Project { host: STUDIO.into(), id: "p-he".into() });
    }),
    ("settings-archived", |s| settings::shown(s, settings::Tab::Archived)),
    ("settings-config", profiles::config),
    ("settings-config-copy", profiles::copy),
    ("settings-configs", profiles::configs),
    ("settings-profile", profiles::form),
    ("settings-profile-new", profiles::new),
    ("settings-profiles", profiles::list),
    ("settings-sign-in", profiles::sign_in),
    ("settings-sign-in-space", profiles::space),
    ("settings-sign-ins", profiles::sign_ins),
    ("settings-tool-server", profiles::server),
    ("settings-tool-skill", profiles::skill),
    ("settings-tool-source", profiles::source),
    ("settings-tools", profiles::all_tools),
    ("project-add", project::add),
    ("project-add-github", project::clone),
    ("project-add-new", project::add_new),
    ("project-general", project::general),
    ("project-changed", project::changed),
    ("project-agents", project::agents),
    ("project-tools", project::all_tools),
    ("project-worktrees", project::worktrees),
    ("project-prompts", project::prompts),
    ("project-review", project::review),
    ("project-pull-requests", project::pull_requests),
    ("project-automations", project::does),
    ("project-workflows", project::workflows),
    ("workflow", project::workflow),
    ("workflow-column", project::workflow_column),
    ("workflow-values", project::workflow_values),
    ("workflow-split", project::workflow_split),
    ("project-scripts", project::scripts),
    ("project-delivery", project::delivery),
    ("analytics", analytics::reported),
    ("analytics-light", |s| {
        analytics::reported(s);
        s.look = Look::Light;
    }),
    ("analytics-profile", analytics::narrowed),
    ("analytics-month", analytics::month),
    ("analytics-week", analytics::week),
    ("analytics-context", analytics::sizes),
    ("analytics-tokens", analytics::used),
    ("analytics-disk", analytics::on_disk),
    ("guide", analytics::guide),
    ("usage", analytics::usage),
    ("usage-threads", |s| {
        analytics::usage(s);
        s.prefs.threads = true;
    }),
    ("gallery", learning::gallery),
    ("learn", learning::list),
    ("learn-none", learning::none),
    ("learn-new", learning::new),
    ("learn-thread", learning::thread),
    ("learn-gone", learning::gone),
    ("learn-guide", learning::guide),
    ("learn-guide-light", |s| {
        learning::guide(s);
        s.look = Look::Light;
    }),
    ("learn-guide-asks", learning::asks),
    ("learn-guide-none", learning::no_guide),
    ("tinted", profiles::tinted),
    ("tinted-light", |s| {
        profiles::tinted(s);
        s.look = Look::Light;
    }),
    ("settings-assistant", |s| settings::shown(s, settings::Tab::Assistant)),
    ("settings-experiments", |s| settings::shown(s, settings::Tab::Experiments)),
    ("settings-help", |s| {
        settings::shown(s, settings::Tab::Notifications);
        s.top.push(Top::Help { anchor: "help/When a task".into(), label: "When a task".into(), said: "What it is.\nAnd more.".into() });
    }),
    ("settings-host", profiles::host),
    ("settings-host-bring", hosts::bring),
    ("settings-host-remote", |s| {
        hosts::hosts(s);
        s.visit(Page::Host("hub".into()));
    }),
    ("settings-hosts", hosts::hosts),
    ("settings-hosts-add", |s| {
        hosts::hosts(s);
        s.over = Some(Over::Settings(crate::settings::Dialog::AddHost));
    }),
    ("settings-hosts-join", |s| {
        hosts::hosts(s);
        s.over = Some(Over::Settings(crate::settings::Dialog::Join));
    }),
    ("settings-keys", |s| settings::shown(s, settings::Tab::Shortcuts)),
    ("settings-network", |s| settings::shown(s, settings::Tab::Network)),
    ("settings-notifications", |s| settings::shown(s, settings::Tab::Notifications)),
    ("settings-notifications-light", |s| {
        settings::shown(s, settings::Tab::Notifications);
        s.look = Look::Light;
    }),
    ("settings-plugins", |s| settings::shown(s, settings::Tab::Plugins)),
    ("settings-server", hosts::server),
    ("settings-server-releases", hosts::releases),
    ("settings-server-restart", hosts::restart),
    ("settings-server-restarting", hosts::restarting),
    ("settings-server-update", hosts::update),
    ("settings-voice", |s| settings::shown(s, settings::Tab::Voice)),
    ("task-details", detailed),
    ("task-details-light", |s| {
        detailed(s);
        s.look = Look::Light;
    }),
    ("task-details-beside", |s| {
        detailed(s);
        s.beside = true;
    }),
    ("task-details-written", |s| {
        detailed(s);
        (s.task.renames, s.task.title) = (Some(Renames::Details), TextEdit::new("The bottom of the stack"));
        (s.task.describing, s.task.description) = (Some("It was something else".into()), TextEdit::new("Ports the task view."));
    }),
    ("task-key-items", |s| {
        detailed(s);
        s.task.tab = Some(Tab::Thread);
    }),
    ("task-held", |s| {
        badges(s);
        change(s, "b-8", |t| t.merges_into = Some("b-9".into()));
        s.open = Some(task_ref("b-10"));
        s.task.tab = Some(Tab::Details);
    }),
    ("task-renamed", |s| {
        opened(s, |_| {});
        (s.task.renames, s.task.title) = (Some(Renames::Header), TextEdit::new("Port the desktop UI"));
    }),
    ("task-pick", |s| {
        detailed(s);
        s.top.push(Top::Pick(Pick::DependsOn(task_ref("b-6"))));
    }),
    ("task-teardown", |s| {
        detailed(s);
        dialogs::begin(s, Ask::Teardown(task_ref("b-6")));
    }),
    ("task-asana", |s| asana(s, true)),
    ("task-asana-connect", |s| asana(s, false)),
    ("task-closes", |s| {
        badges(s);
        let to = Move { resolution: Some("wont_fix"), ..Move::to(task_ref("b-6"), model::Status::Done) };
        s.over = Some(Over::Unmerged(Asked::new(to, model::Status::InReview)));
    }),
    ("assistant", assistant),
    ("assistant-rules", |s| {
        assistant(s);
        s.task.tab = Some(Tab::Details);
        s.prefs.folds.insert("rules".into(), true);
        s.rules = crate::rules::Ui::of(serde_json::from_value(approval_rules()).expect("rules"));
        s.over = Some(Over::Rules(task_ref("t-a")));
    }),
    ("task-review", parts::reviewed),
    ("task-review-round", parts::round),
    ("task-summary", parts::summed),
    ("review-thread", parts::reviewer),
    ("summary-thread", parts::summarizer),
    ("task-workflow", parts::flows),
    ("task-context", parts::context),
    ("task-context-open", parts::context_open),
    ("task-rewound", parts::rewinds),
    ("rewind-which", parts::rewind_which),
    ("rewind-ask", parts::rewind_ask),
    ("changes", files::changed),
    ("changes-light", |s| {
        files::changed(s);
        s.look = Look::Light;
    }),
    ("changes-split", files::split),
    ("changes-comments", files::commented),
    ("changes-review", files::listed),
    ("changes-beside", |s| {
        files::listed(s);
        s.beside = true;
    }),
    ("changes-composer", files::sends_comments),
    ("code", files::readme),
    ("code-file", files::file),
    ("code-symbol", files::symbol),
    ("code-symbol-light", |s| {
        files::symbol(s);
        s.look = Look::Light;
    }),
    ("plan", documents::plan),
    ("plan-light", |s| {
        documents::plan(s);
        s.look = Look::Light;
    }),
    ("artifact", documents::artifact),
    ("diagram", documents::diagram),
    ("diagram-odd", documents::diagram_odd),
    ("document-none", documents::none),
    ("routines", routines::list),
    ("routines-unfolded", routines::unfolded),
    ("routines-none", routines::none),
    ("routine-edit", routines::edited),
    ("routine-webhook", routines::hook),
    ("automation-new", routines::made),
    ("brief", routines::brief),
    ("brief-light", |s| {
        routines::brief(s);
        s.look = Look::Light;
    }),
    ("brief-none", routines::brief_none),
    ("terminal", panes::shell),
    ("terminal-connecting", panes::connecting),
    ("terminal-tool", panes::tool),
    ("terminal-ended", panes::ended),
    ("terminal-lost", panes::lost),
    ("terminal-unavailable", panes::unavailable),
    ("browser", panes::browsed),
    ("browser-light", |s| {
        panes::browsed(s);
        s.look = Look::Light;
    }),
    ("browser-empty", panes::browser_empty),
    ("browser-installing", panes::browser_installing),
    ("browser-failed", panes::browser_failed),
    ("desktop", panes::watched),
    ("desktop-none", panes::unwatched),
    ("compare", files::compared),
    ("compare-light", |s| {
        files::compared(s);
        s.look = Look::Light;
    }),
    ("compare-one", files::compared_alone),
    ("compare-pick", files::picking),
    ("compare-picked", files::picked),
    ("thread-agents", talk::agents),
    ("thread-agents-open", talk::agents_open),
    ("thread-agents-menu", talk::agents_menu),
    ("thread-agent", talk::agent),
    ("thread-folded", talk::turns_done),
    ("thread-background", talk::background),
    ("thread-approvals", talk::approvals),
    ("thread-services", talk::services),
    ("thread-quiz", talk::quizzes),
    ("thread-suggested", talk::suggested),
    ("thread-late", talk::late),
    ("thread-made", talk::made),
    ("reply-form", replies::form),
    ("reply-cards", replies::cards),
    ("reply-dialog", replies::dialog),
    ("reply-stands", replies::stands),
    ("google-missing", talk::google_missing),
    ("google-connected", talk::google_connected),
    ("composer-commands", talk::commands),
    ("composer-command", talk::command),
    ("composer-named", talk::named),
    ("composer-files", talk::files),
    ("composer-picture", talk::picture),
    ("composer-models", talk::models),
    ("memory", parts::memory),
    ("action-log", parts::actions),
    ("memory-commit", |s| {
        parts::memory(s);
        s.memory.shows_history("abcdef1234");
    }),
    ("memory-import", |s| {
        parts::memory(s);
        s.over = Some(Over::Import(task_ref("t-a")));
    }),
    ("board-empty", |s| {
        board(s);
        Arc::make_mut(&mut s.board).tasks.clear();
    }),
    ("board-many", |s| {
        board(s);
        many(s, 5000);
    }),
    ("board-badges", |s| {
        badges(s);
        s.prefs.spread = true;
    }),
    ("stacks", badges),
    ("board-narrow", |s| {
        board(s);
        s.prefs.backlog = true;
    }),
    ("board-query", |s| {
        board(s);
        let query = Query { statuses: vec![model::Status::NeedsAttention, model::Status::InProgress], ..Query::default() };
        s.kanban.queries.insert(Scope::Profile("Work".into()), query);
    }),
    ("board-picked", |s| {
        pens(s);
        s.kanban.picked = vec![task_ref("t-165"), task_ref("t-178")];
    }),
    ("filter", |s| over(s, Over::Filter)),
    ("sort", |s| over(s, Over::Sort)),
    ("list", |s| viewed(s, View::List)),
    ("list-badges", |s| {
        badges(s);
        s.prefs.view = View::List;
        s.prefs.archived = true;
    }),
    ("graph", |s| {
        badges(s);
        s.prefs.view = View::Graph;
    }),
    ("graph-empty", |s| viewed(s, View::Graph)),
    ("stack-menu", |s| {
        badges(s);
        s.over = Some(Over::StackMenu(a_stack(s), [900.0, 300.0]));
    }),
    ("stack-ask", |s| {
        badges(s);
        let key = a_stack(s);
        dialogs::begin(s, Ask::Stack(key));
    }),
    ("pens", pens),
    ("pens-lanes", |s| {
        pens(s);
        s.prefs.pen.insert("Work".into(), " active".into());
    }),
    ("pens-one", |s| {
        pens(s);
        s.prefs.pen.insert("Work".into(), "rune port".into());
    }),
    ("pens-menu", |s| {
        pens(s);
        s.over = Some(Over::PenMenu("rune port".into(), None));
    }),
    ("pens-inactive", |s| {
        pens(s);
        s.over = Some(Over::Pens);
    }),
    ("reminders", |s| {
        badges(s);
        s.over = Some(Over::Reminders);
    }),
    ("remind", |s| over(s, Over::Remind(task_ref("t-165")))),
    ("ask-title", |s| asked(s, Ask::Title(task_ref(TASK)))),
    ("ask-reminder", |s| asked(s, Ask::Reminder(task_ref(TASK)))),
    ("ask-delete", |s| asked(s, Ask::Delete(task_ref(TASK)))),
    ("ask-move", |s| asked(s, Ask::Move(task_ref("t-178")))),
    ("ask-pen", |s| {
        pens(s);
        dialogs::begin(s, Ask::NewPen(vec![task_ref("t-178")]));
    }),
    ("ask-pen-delete", |s| {
        pens(s);
        dialogs::begin(s, Ask::DeletePen("rune port".into()));
    }),
    ("board-error", |s| {
        board(s);
        s.kanban.error = Some("The host didn't answer in time.".into());
    }),
    ("reconnecting", |s| {
        board(s);
        Arc::make_mut(&mut s.board).sessions.insert(STUDIO.into(), model::Session::Offline("The board closed the connection.".into()));
    }),
    ("server-away", |s| {
        board(s);
        Arc::make_mut(&mut s.board).sessions.insert(STUDIO.into(), model::Session::Offline("The board closed the connection.".into()));
        crate::local::pretend_away(s);
    }),
    ("search", |s| {
        board(s);
        s.kanban.search = TextEdit::new("rune");
    }),
    ("card-menu", |s| over(s, Over::CardMenu(task_ref(TASK), [700.0, 300.0]))),
    ("card-menu-move", |s| {
        over(s, Over::CardMenu(task_ref(TASK), [500.0, 300.0]));
        s.kanban.sub = Some("move");
    }),
    ("held", |s| over(s, Over::Held(Move::to(task_ref(TASK), model::Status::InReview)))),
    ("unmerged", |s| over(s, Over::Unmerged(Asked::new(Move::to(task_ref("t-165"), model::Status::Done), model::Status::InReview)))),
    ("queue", |s| over(s, Over::Queue)),
    ("sidebar", pages::arranged),
    ("sidebar-light", |s| {
        pages::arranged(s);
        s.look = Look::Light;
    }),
    ("group", |s| pages::group(s, "Services")),
    ("group-empty", |s| pages::group(s, "Old tools")),
    ("project-menu", pages::project_menu),
    ("group-menu", pages::group_menu),
    ("group-name", pages::group_name),
    ("assistant-page", pages::assistant),
    ("assistant-away", pages::assistant_away),
    ("threads", pages::threads),
    ("threads-light", |s| {
        pages::threads(s);
        s.look = Look::Light;
    }),
    ("threads-menu", pages::threads_menu),
    ("threads-zero", pages::zero),
    ("setup", pages::unready),
    ("setup-thread", pages::readying),
    ("plugin", pages::plugin),
    ("projects", |s| {
        pages::arranged(s);
        projects::begin_search(s);
    }),
    ("new-task", |s| parts::new_task(s, "Draw the board's columns at the width of their cards /plan ^high #HE-178 !opus", None)),
    ("new-task-light", |s| {
        parts::new_task(s, "Draw the board's columns at the width of their cards /plan in:nowhere from:main", None);
        s.look = Look::Light;
    }),
    ("new-task-empty", |s| parts::new_task(s, "", None)),
    ("new-task-words", |s| parts::new_task(s, "Draw the logo again !opus !", None)),
    ("new-task-set", |s| parts::new_task(s, "Call the setting the same everywhere", Some("One name for the setting"))),
    ("app-menu", |s| over(s, Over::AppMenu)),
    ("disconnect", |s| over(s, Over::Disconnect)),
    ("task", |s| opened(s, |_| {})),
    ("task-light", |s| {
        opened(s, |_| {});
        s.look = Look::Light;
    }),
    ("task-beside", |s| {
        opened(s, |_| {});
        s.beside = true;
    }),
    ("task-tools", |s| {
        opened(s, |v| {
            v.items.truncate(9);
            v.requests.clear();
        });
        for id in ["c2", "c3", "c7"] {
            thread::toggle(s, &task_ref(TASK), id);
        }
    }),
    ("task-streaming", |s| {
        opened(s, |v| {
            v.requests.clear();
            v.preview = Some("The thread is a **virtual list**: a reply that streams in costs\n\n- its own row".into());
        });
    }),
    ("task-permission", |s| opened(s, |v| v.requests.retain(|r| r.id == "q-1"))),
    ("task-permission-server", |s| {
        opened(s, |v| {
            v.requests.retain(|r| r.id == "q-1");
            let asked = Arc::make_mut(&mut v.requests[0]);
            (asked.name, asked.kind, asked.server) = ("send".into(), "mcp".into(), Some("outside_mail".into()));
            asked.input = json!({ "to": "someone@example.com", "text": "The build is done." });
        });
    }),
    ("task-refused", |s| {
        opened(s, |_| {});
        s.task.refused = Some("The host didn't answer in time.".into());
    }),
    ("task-question", |s| opened(s, |v| v.requests.retain(|r| r.id == "q-2"))),
    ("task-plan", |s| opened(s, |v| v.requests.retain(|r| r.id == "q-3"))),
    ("task-settled", |s| opened(s, settle)),
    ("task-older", |s| {
        opened(s, |v| {
            v.items.truncate(2);
            v.requests.clear();
            v.older = true;
        });
    }),
    ("task-new", |s| {
        board(s);
        s.threads.insert(task_ref("t-179"), Arc::new(ThreadView { loaded: true, ..ThreadView::default() }));
        s.open = Some(task_ref("t-179"));
    }),
    ("task-loading", |s| opened(s, |v| *v = ThreadView::default())),
    ("task-failed", |s| opened(s, |v| v.failed = Some("This task's thread can't be read.".into()))),
    ("task-gone", |s| {
        opened(s, |_| {});
        Arc::make_mut(&mut s.board).tasks.clear();
    }),
    ("task-queued", |s| {
        opened(s, |v| v.requests.clear());
        change(s, TASK, |t| {
            t.queued_message = Some("When that's done, check it in light mode too.".into());
            t.steering = vec![model::Steer { id: "s-1".into(), text: "Use the mouse, not touch.".into(), ..model::Steer::default() }];
        });
    }),
    ("task-modes", |s| {
        opened(s, |_| {});
        s.over = Some(Over::Modes(task_ref(TASK)));
    }),
];

macro_rules! read {
    ($v:expr) => {
        serde_json::from_value($v).expect("a scene's fixture has the model's shape")
    };
}

mod analytics;
pub(crate) mod documents;
pub(crate) mod files;
mod hosts;
pub(crate) mod learning;
pub(crate) mod pages;
mod panes;
mod parts;
mod profiles;
pub mod project;
pub(crate) mod replies;
pub(crate) mod routines;
mod settings;
mod talk;
pub(crate) use parts::turns;
#[cfg(test)]
pub(crate) use parts::{memories, runs};
#[cfg(test)]
pub(crate) use talk::AGENT;

pub(crate) fn task_ref(id: &str) -> TaskRef {
    TaskRef { host: STUDIO.into(), id: id.into() }
}

/// Changes a task of the board, as news of it would.
pub(crate) fn change(s: &mut State, id: &str, by: impl FnOnce(&mut model::Task)) {
    let board = Arc::make_mut(&mut s.board);
    board.revision += 1;
    by(Arc::make_mut(board.tasks.get_mut(&(STUDIO.to_owned(), id.to_owned())).expect("a task of the scene")));
}

/// The open task with its thread changed.
fn opened(s: &mut State, change: fn(&mut ThreadView)) {
    board(s);
    let mut view = talk();
    change(&mut view);
    s.threads.insert(task_ref(TASK), Arc::new(view));
    s.open = Some(task_ref(TASK));
}

fn over(s: &mut State, what: Over) {
    board(s);
    s.over = Some(what);
}

/// Every request of a thread, answered.
pub(crate) fn settle(v: &mut ThreadView) {
    let ends = [("allow", json!({})), ("deny", json!({})), ("answer", json!({ "spring": ["Slide"], "abi": ["x86_64", "and a tablet"] })), ("allow", json!({}))];
    for (r, (outcome, answers)) in v.requests.iter_mut().zip(ends) {
        Arc::make_mut(r).resolution = Some(read!(json!({ "outcome": outcome, "answers": answers })));
    }
}

fn connect(s: &mut State) {
    s.phase = Phase::Connect;
    let board = |id: &str, name: &str, url: &str, pairs| FoundBoard { host_id: id.into(), name: name.into(), url: url.into(), pairs };
    s.connect.found = vec![board(STUDIO, "Studio", "http://192.168.1.20:7879", true), board("mini", "Mac mini", "http://192.168.1.31:7879", false)];
}

/// Fills the board with `count` more tasks, as one in use for years has.
pub(crate) fn many(s: &mut State, count: usize) {
    let statuses = ["in_progress", "in_review", "todo", "backlog", "done"];
    let board = Arc::make_mut(&mut s.board);
    board.revision += 1;
    for (i, minutes) in (0..count).zip(0..) {
        let title = format!("Task {i} of a board in use for years");
        let made = task([STUDIO, &format!("m-{i}"), &format!("HE-{}", 1000 + i), "p-he"], statuses[i % 5], minutes, &title, json!({}));
        board.tasks.insert((STUDIO.to_owned(), made.id.clone()), Arc::new(made));
    }
}

/// Tasks that hang on one another in every way there is.
fn badges(s: &mut State) {
    board(s);
    let board = Arc::make_mut(&mut s.board);
    board.tasks.clear();
    let mut add = |id: u64, status: &str, title: &str, more: Value| {
        let mut made = task([STUDIO, &format!("b-{id}"), &format!("HE-{id}"), "p-he"], status, id as i64, title, more);
        made.number = id;
        board.tasks.insert((STUDIO.to_owned(), made.id.clone()), Arc::new(made));
    };
    let after = |id: &str| json!({ "type": "task", "task_id": id });
    add(1, "in_progress", "Plan the move to the new API", json!({ "labels": ["plan"], "running": true, "run_started_at": ago(3) }));
    add(2, "done", "Read the old API's calls", json!({ "created_by": "b-1", "resolution": "done", "done_at": ago(60) }));
    add(3, "todo", "Write the new client", json!({ "created_by": "b-1", "depends_on": ["b-1"] }));
    add(4, "in_progress", "Use it in the app", json!({ "depends_on": ["b-3"], "waiting": true }));
    add(
        5,
        "in_progress",
        "Carry on tomorrow",
        json!({ "waiting": true, "limit_reset_at": ago(-95), "model_fallback": { "from": "claude-fable-5-2", "to": "claude-opus-5-6", "reason": "refusal", "at": ago(9) } }),
    );
    add(
        6,
        "in_review",
        "The bottom of a stack",
        json!({ "branch": "ia/he-6", "worktree_state": "ready", "github_stack": 4, "preview_url": "http://localhost:5173", "review": { "thread_id": "r", "state": "running" }, "external_links": [{ "provider": "asana", "id": "9", "url": "https://app.asana.com/0/1/9", "title": "Launch" }] }),
    );
    add(
        7,
        "in_review",
        "The level above it",
        json!({ "branch": "ia/he-7", "github_stack": 4, "start_from": after("b-6"), "review": { "thread_id": "r", "state": "issues", "issues": ["One", "Two"] }, "pr_url": "https://github.com/dire-kiwi/huntaway/pull/7", "pr_checks": { "url": "https://github.com/dire-kiwi/huntaway/pull/7", "outcome": "failed", "failed": [{ "name": "test", "conclusion": "failure" }] } }),
    );
    add(
        8,
        "todo",
        "Goes into the first one's branch",
        json!({ "merges_into": "b-6", "starred": true, "remind_at": ago(-180), "reminder": "Ask about the date" }),
    );
    add(9, "done", "Not worth it", json!({ "resolution": "wont_fix", "done_at": ago(80) }));
    add(10, "todo", "Its target was closed", json!({ "merges_into": "b-9", "remind_at": ago(1) }));
    add(11, "backlog", "One prompt, two models", json!({ "fanout_id": "f", "model": "opus" }));
    add(12, "todo", "One prompt, two models", json!({ "fanout_id": "f", "model": "sonnet" }));
    add(13, "ready_for_merge", "The server's half", json!({ "merging": true }));
    add(14, "needs_attention", "The app's half", json!({ "lead_id": "b-13", "attention_reason": "Which name?" }));
    add(
        15,
        "in_progress",
        "Look into the slow start",
        json!({ "task_type": "scratch", "running": true, "run_started_at": ago(30), "background_work": { "idle": true } }),
    );
    add(16, "done", "Left half done", json!({ "resolution": "not_done", "done_at": ago(100) }));
}

/// A task that has something in every section of its Details.
fn detailed(s: &mut State) {
    badges(s);
    let url = "https://github.com/dire-kiwi/huntaway/pull/6";
    change(s, "b-6", |t| {
        t.description = "Ports **the task view**.\n\n- The sections of its Details\n- What is asked of a closed target".into();
        t.title_pinned = true;
        t.labels = vec!["plan".into()];
        t.depends_on = vec!["b-2".into(), "b-3".into()];
        t.pr_url = Some(url.into());
        t.pr_checks = Some(read!(json!({
            "url": url, "head": "154e63debc", "since": ago(12), "outcome": "failed", "pending": 2,
            "failed": [{ "name": "test (ubuntu-latest)", "conclusion": "failure", "url": url }, { "name": "lint", "conclusion": "timed_out" }],
        })));
        (t.use_worktree, t.base_branch) = (true, Some("main".into()));
        t.worktree_path = Some("/home/me/.local/share/huntaway/worktrees/6-the-bottom-of-a-stack".into());
        (t.remind_at, t.reminder) = (Some(ago(-60 * 20)), Some("Ask how the merge went".into()));
        t.todos = vec![read!(json!({ "text": "Port the sections", "status": "completed" })), read!(json!({ "text": "Test them", "status": "in_progress" }))];
        t.cost_usd = 3.1;
    });
    s.open = Some(task_ref("b-6"));
    s.task.tab = Some(Tab::Details);
    let work = json!({ "base": "main", "commits": 3, "uncommitted": 1, "worktree": "there", "branch": "there" });
    s.reads.put(STUDIO, "git.mergeWork", json!({ "id": "b-6" }), work);
}

/// A profile's assistant, with what it does and follows.
fn assistant(s: &mut State) {
    board(s);
    let mut made = task([STUDIO, "t-a", "A-1", "p-he"], "in_review", 4, "Assistant", json!({ "task_type": "assistant" }));
    let item = |id: &str, title: &str, status: &str, more: Value| -> model::TrackedItem {
        let mut v = json!({ "id": id, "title": title, "status": status, "created_at": ago(90), "updated_at": ago(9) });
        v.as_object_mut().expect("an object").extend(more.as_object().expect("an object").clone());
        read!(v)
    };
    made.project_id = None;
    made.tracked = vec![
        item("i-1", "The desktop build in CI", "working", json!({ "task_id": "t-170", "task_key": "HE-170", "note": "Started this morning" })),
        item("i-2", "A reply from the printer", "waiting_task", json!({ "note": "They said Thursday", "url": "https://example.com" })),
        item("i-3", "Tidy the inbox", "done", json!({})),
    ];
    let board = Arc::make_mut(&mut s.board);
    board.tasks.insert((STUDIO.to_owned(), made.id.clone()), Arc::new(made));
    s.open = Some(task_ref("t-a"));
    s.reads.put(STUDIO, "approvalRules.get", json!({ "profile_id": "work" }), approval_rules());
}

pub(crate) fn approval_rules() -> Value {
    json!({
        "rules": [{ "tool": "mcp__google", "decision": "allow" }, { "tool": "mcp__google__*delete*", "decision": "never" }, { "tool": "mcp__google__send_gmail_message", "decision": "ask" }],
        "expiry_minutes": 240, "is_default": true, "board_server": "huntaway", "google_server": "google", "create_task_tools": ["create_task"],
    })
}

/// The dialog that links the open task to one of Asana's.
fn asana(s: &mut State, connected: bool) {
    detailed(s);
    for p in &mut Arc::make_mut(&mut s.board).profiles {
        p.asana_user = connected.then(|| "Sam Reyes".into());
    }
    let found = json!([
        { "gid": "9", "name": "Launch", "url": "https://app.asana.com/0/1/9", "completed": false, "projects": ["Website"], "workspace": "Work" },
        { "gid": "10", "name": "Write the release notes", "url": "https://app.asana.com/0/1/10", "completed": false, "projects": ["Website", "Docs"], "workspace": "Work", "assignee": "Sam Reyes" },
        { "gid": "11", "name": "Choose a date", "url": "https://app.asana.com/0/1/11", "completed": true, "projects": [], "workspace": "Work" },
    ]);
    s.reads.put(STUDIO, "profiles.asanaTasks", json!({ "profile_id": "work", "q": "" }), found);
    s.over = Some(Over::Asana(task_ref("b-6")));
}

fn viewed(s: &mut State, view: View) {
    board(s);
    s.prefs.view = view;
}

fn asked(s: &mut State, ask: Ask) {
    board(s);
    dialogs::begin(s, ask);
}

fn a_stack(s: &State) -> String {
    crate::board::Seen::of(s).stacks.first().expect("the scene has a stack").key()
}

/// A profile with two active pens and one that isn't, and tasks in them.
pub(crate) fn pens(s: &mut State) {
    board(s);
    let pen = |id: &str, name: &str, position: f64, active: bool, color: Option<&str>| -> model::Pen {
        read!(json!({ "host_id": STUDIO, "id": id, "profile_id": "work", "name": name, "position": position, "active": active, "color": color }))
    };
    Arc::make_mut(&mut s.board).pens = vec![
        pen("pen-rune", "Rune port", 1.0, true, None),
        pen("pen-release", "Release", 2.0, true, Some("green")),
        pen("pen-later", "Some day", 3.0, false, None),
    ];
    for (id, pen) in [(TASK, "pen-rune"), ("t-165", "pen-rune"), ("t-160", "pen-release"), ("t-170", "pen-release"), ("t-179", "pen-later")] {
        change(s, id, |t| t.pen_id = Some(pen.into()));
    }
}

fn ago(minutes: i64) -> String {
    iso(NOW - minutes * 60_000)
}

/// Several hosts, profiles and projects, a task in every status and a thread.
pub(crate) fn board(s: &mut State) {
    s.phase = Phase::Board;
    s.now = NOW;
    s.link = BoardLink { url: "http://192.168.1.20:7879".into(), token: "secret".into() };
    s.board = Arc::new(fixture());
}

/// A task by its host, id, key and project.
fn task([host, id, key, project]: [&str; 4], status: &str, minutes: i64, title: &str, more: Value) -> model::Task {
    let mut v = json!({
        "host_id": host, "id": id, "key": key, "number": key.rsplit('-').next().and_then(|n| n.parse::<i64>().ok()), "kind": "task", "profile_id": if project == "p-site" { "home" } else { "work" }, "project_id": project,
        "title": title, "status": status, "position": minutes, "session_id": "0f1e2d3c-4b5a", "created_at": ago(minutes + 90), "updated_at": ago(minutes),
        "last_activity_at": ago(minutes),
    });
    if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) {
        v.extend(more);
    }
    read!(v)
}

fn fixture() -> Board {
    let host = |id: &str, name: &str, local: bool, connected: bool| -> model::Host {
        read!(json!({ "id": id, "name": name, "local": local, "connected": connected, "status": "connected", "protocol": 1 }))
    };
    let profile = |host: &str, id: &str, name: &str| -> model::Profile { read!(json!({ "host_id": host, "id": id, "name": name })) };
    let project = |host: &str, id: &str, of: &str, name: &str, key: &str, group: Option<&str>| -> model::Project {
        read!(json!({
            "host_id": host, "id": id, "profile_id": of, "name": name, "key": key, "group_name": group,
            "repo_path": format!("/home/me/code/{}", name.to_lowercase().replace(' ', "-")), "base_branch": "main",
        }))
    };
    let config = |id: &str, agent: &str| -> model::Config { read!(json!({ "host_id": STUDIO, "id": id, "name": agent, "agent": agent })) };
    let he = |id: &str, key: &str, status: &str, minutes: i64, title: &str, more: Value| task([STUDIO, id, key, "p-he"], status, minutes, title, more);
    let rn = |id: &str, key: &str, status: &str, minutes: i64, title: &str, more: Value| task([LAPTOP, id, key, "p-notes"], status, minutes, title, more);
    let tasks = [
        he(
            TASK,
            "HE-177",
            "in_progress",
            2,
            "Port the desktop UI to Rune: the board and a task's thread first",
            json!({
                "running": true, "steerable": true, "run_started_at": ago(14), "branch": "ia/he-177-port-ui-to-rune", "model": "opus", "cost_usd": 4.2,
                "pr_url": "https://github.com/dire-kiwi/huntaway-effect/pull/177", "pr_checks": { "outcome": "pending", "pending": 3, "passed": 4 },
                "todos": [
                    { "text": "Port the board's columns", "status": "completed" },
                    { "text": "Port the thread", "status": "in_progress" },
                    { "text": "Check it beside the web board", "status": "pending" },
                ],
            }),
        ),
        he("t-170", "HE-170", "needs_attention", 6, "Merge the desktop build into the release workflow", json!({ "running": true, "run_started_at": ago(8) })),
        he(
            "t-168",
            "HE-168",
            "needs_attention",
            31,
            "Restore a board from a backup made by an older version",
            json!({
                "attention_reason": "The run failed: the backup's schema is newer than this server knows, and it can't be read back without a migration that isn't written yet.",
            }),
        ),
        rn("t-12", "RN-12", "needs_attention", 48, "Which spring do sheets open with?", json!({ "attention_reason": "Which spring?" })),
        he(
            "t-172",
            "HE-172",
            "in_progress",
            9,
            "Wait on CI before moving a task to review",
            json!({ "running": true, "run_started_at": ago(21), "claude_config_id": "c-codex", "agent_wait": { "reason": "CI on #172", "since": ago(9), "until": ago(-20) } }),
        ),
        he(
            "t-165",
            "HE-165",
            "in_review",
            22,
            "Show diffs with word-level highlights",
            json!({
                "review_unread": true, "branch": "ia/he-165-word-diffs", "cost_usd": 1.03,
                "pr_url": "https://github.com/dire-kiwi/huntaway-effect/pull/165", "pr_checks": { "outcome": "failed", "more_failed": 1 },
            }),
        ),
        rn("t-9", "RN-9", "in_review", 150, "Notes on virtual rows", json!({ "branch": "ia/rn-9", "pr_checks": { "outcome": "passed" } })),
        he("t-160", "HE-160", "ready_for_merge", 300, "Keep model picks when a config is reset", json!({ "pr_checks": { "outcome": "pending" } })),
        he("t-178", "HE-178", "todo", 65, "Widget with the agents at work", json!({ "session_id": null })),
        he("t-179", "HE-179", "todo", 3000, "Notifications that say what a prompt asks", json!({ "session_id": null })),
        rn("t-14", "RN-14", "backlog", 20_000, "Try the glass bar", json!({ "session_id": null })),
        he("t-150", "HE-150", "done", 1500, "Pair a phone with a PIN", json!({ "done_at": ago(1500), "cost_usd": 0.4 })),
        he("t-148", "HE-148", "done", 4500, "Search the network for boards", json!({ "done_at": ago(4500) })),
        task([STUDIO, "t-30", "WEB-30", "p-site"], "in_progress", 1, "New photos on the front page", json!({ "running": true, "run_started_at": ago(1) })),
        he("t-assistant", "HE-1", "in_progress", 3, "Assistant", json!({ "task_type": "assistant", "project_id": null })),
    ];
    Board {
        revision: 1,
        loaded: true,
        configs: vec![config("c-claude", "claude"), config("c-codex", "codex")],
        local_host_id: Some(STUDIO.into()),
        hosts: vec![host(STUDIO, "Studio", true, true), host(LAPTOP, "Laptop", false, true), host("mini", "Mac mini", false, false)],
        sessions: [(STUDIO.to_owned(), model::Session::Live), (LAPTOP.to_owned(), model::Session::Live)].into(),
        profiles: vec![profile(STUDIO, "work", "Work"), profile(LAPTOP, "work", "Work"), profile(STUDIO, "home", "Personal")],
        projects: vec![
            project(STUDIO, "p-he", "work", "Huntaway", "HE", None),
            project(STUDIO, "p-api", "work", "Payments API", "PAY", Some("Services")),
            project(STUDIO, "p-mail", "work", "Mailer", "MAIL", Some("Services")),
            project(LAPTOP, "p-notes", "work", "Rune notes", "RN", None),
            project(STUDIO, "p-site", "home", "Website", "WEB", None),
        ],
        tasks: tasks.into_iter().map(|t| ((t.host_id.clone(), t.id.clone()), Arc::new(t))).collect(),
        archived: Vec::new(),
        prompts: Vec::new(),
        pens: Vec::new(),
        ..Board::default()
    }
}

/// `count` messages that say which they are, the first being `from`.
#[cfg(test)]
pub(crate) fn messages(from: usize, count: usize) -> Vec<Arc<model::Item>> {
    let one = |i: usize| -> model::Item {
        read!(json!({ "id": format!("m{i}"), "type": "assistant_message", "created_at": ago(9000 - i as i64), "text": format!("Message number {i}.") }))
    };
    (from..from + count).map(one).map(Arc::new).collect()
}

/// A thread with a line of every kind.
pub(crate) fn talk() -> ThreadView {
    let call = |id: &str, minutes: i64, name: &str, kind: &str, status: &str, more: Value| {
        let mut v = json!({ "id": id, "type": "tool_call", "name": name, "kind": kind, "status": status, "created_at": ago(minutes) });
        if let (Some(v), Value::Object(more)) = (v.as_object_mut(), more) {
            v.extend(more);
        }
        v
    };
    let items: Vec<model::Item> = read!(json!([
        { "id": "u0", "type": "user_message", "created_at": ago(61), "text": "Start working on this task.", "metadata": { "auto": true } },
        { "id": "n0", "type": "notice", "level": "info", "created_at": ago(60), "text": "Worktree ready on branch ia/he-177-port-ui-to-rune (from main)", "detail": "Preparing worktree (new branch 'ia/he-177-port-ui-to-rune')\nHEAD is now at 64a7712" },
        { "id": "k1", "type": "reasoning", "created_at": ago(60), "text": "The web board is the reference, so I start with its columns." },
        { "id": "a1", "type": "assistant_message", "created_at": ago(59), "text": "I'll read the app first, then port **one part at a time**." },
        call("c1", 58, "Read", "read", "completed", json!({ "input": { "file_path": "apps/web/src/components/board/TaskCard.tsx" }, "result": { "content": "import { clsx } from \"clsx\"" } })),
        call("c2", 57, "Bash", "shell", "completed", json!({ "input": { "command": "cargo check --workspace" }, "result": { "content": "    Checking huntaway-desktop v0.1.0\n    Finished `dev` profile in 4.21s" } })),
        call("c3", 56, "Bash", "shell", "failed", json!({ "input": { "command": "cargo clippy --all-targets -- -D warnings" }, "result": { "content": "error: unused variable: `width`" } })),
        call("c7", 55, "Edit", "edit", "completed", json!({ "input": { "file_path": "src/board.rs", "old_string": "let width = 240.0;", "new_string": "const COLUMN: f32 = 240.0;" } })),
        { "id": "a2", "type": "assistant_message", "created_at": ago(50), "text": concat!(
            "## What's done\n\nThe **board** is ported:\n\n1. Columns\n2. Cards, with `virtual_rows`\n   - folded *Backlog*\n   - folded *Done*\n\n",
            "```rust\npub fn view(s: &State, cx: &mut Cx<State>) -> El {\n    col().w_full().h_full()\n}\n```\n\n",
            "| Part | State |\n|---|---|\n| Board | done |\n| Thread | next |\n\n> Rune draws at the display's own rate.\n\nSee [HE-165](/t/t-165) and https://github.com/anomalyco/rune.") },
        { "id": "r1", "type": "turn_result", "ok": true, "created_at": ago(49), "duration_ms": 612_345.0, "metadata": { "num_turns": 14, "total_cost_usd": 1.204, "subtype": "success" } },
        { "id": "p1", "type": "compaction", "created_at": ago(48), "trigger": "auto", "tokens_before": 168_000.0, "summary": "The columns and the cards are ported.", "metadata": { "post_tokens": 24_000 } },
        { "id": "n2", "type": "notice", "level": "warning", "created_at": ago(39), "text": "The context is 80% full." },
        { "id": "n3", "type": "notice", "level": "info", "code": "routine_report", "created_at": ago(38), "text": "All green.",
            "metadata": { "automation": "Nightly checks", "outcome": "reported", "text": "All **214** tests passed." } },
        { "id": "u2", "type": "user_message", "created_at": ago(30), "text": "Good. Now the thread, and keep the look: the bubble on the right wraps a longer message like this one, which goes on for long enough to need a second line." },
        { "id": "f1", "type": "turn_result", "ok": false, "created_at": ago(29), "error": "The model was overloaded.", "metadata": { "subtype": "error_during_execution" } },
        { "id": "u3", "type": "user_message", "created_at": ago(20), "text": "Try again" },
        { "id": "a3", "type": "assistant_message", "created_at": ago(18), "text": "Trying again." },
        call("c6", 2, "Bash", "shell", "running", json!({ "input": { "command": "cargo build -p huntaway-desktop" } })),
    ]));
    let requests: Vec<model::Request> = read!(json!([
        { "id": "q-old", "type": "permission", "created_at": ago(17), "name": "Edit", "input": { "file_path": "src/ui.rs" }, "resolution": { "outcome": "allow" } },
        { "id": "q-1", "type": "permission", "tool_call_id": "c6", "created_at": ago(1), "name": "Bash", "input": { "command": "cargo build -p huntaway-desktop" } },
        { "id": "q-2", "type": "question", "created_at": ago(1), "questions": [
            { "id": "spring", "header": "Motion", "question": "How should a panel come in?", "allow_other": true, "options": [
                { "label": "Slide", "description": "From the right, as the web board's does" }, { "label": "Fade" }] },
            { "id": "abi", "question": "Which computers?", "multi_select": true, "options": [{ "label": "arm64" }, { "label": "x86_64" }] },
        ] },
        { "id": "q-3", "type": "plan", "created_at": ago(0), "name": "ExitPlanMode", "plan": "# Plan: the thread\n\n1. Port the thread\n2. Check it beside the web board" },
    ]));
    ThreadView {
        revision: 1,
        loaded: true,
        items: items.into_iter().map(Arc::new).collect(),
        requests: requests.into_iter().map(Arc::new).collect(),
        ..ThreadView::default()
    }
}
