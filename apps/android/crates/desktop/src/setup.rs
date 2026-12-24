//! What a project shows in place of its board until its folder can have worktrees: what is missing, and a thread whose
//! agent sees to it (apps/web/src/components/task/WorktreeSetup.tsx).

use std::time::Duration;

use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::sidebar::needs_setup;
use huntaway_client::model::Project;
use rune::tok::TextStyle;
use rune::{Cx, El, Key, KeyEvent, TextEdit, Tx, col, row, spacer, text};
use serde_json::json;

use crate::action::{self, Action};
use crate::page::{Page, Stands};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{composer, icons, task};

const MESSAGE: &str = "setup/message";
/// How often the folder is looked at.
const LOOK: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Ui {
    /// What the agent should know first, and the project it is written for.
    pub message: TextEdit,
    of: Option<Scope>,
    /// The thread this page opened, which leaves with it.
    shown: Option<TaskRef>,
    checking: Action,
    leaving: Action,
    starting: Action,
}

impl State {
    /// The project whose folder isn't ready, while its page is where its board would be.
    pub fn unready(&self) -> Option<&Project> {
        if self.page != Page::Board || self.prefs.threads {
            return None;
        }
        let Some(Scope::Project { host, id }) = self.scope() else { return None };
        self.project(&host, &id).filter(|p| needs_setup(p))
    }

    /// The thread that gets the shown project ready.
    pub fn setup_thread(&self) -> Option<TaskRef> {
        let p = self.unready()?;
        let t = TaskRef { host: p.host_id.clone(), id: p.setup_task_id.clone()? };
        self.task(&t).is_some().then_some(t)
    }
}

/// Opens the thread of the page that is shown, and closes the one of a page that isn't any more.
pub fn follow(s: &mut State) -> bool {
    let of = s.unready().and_then(|_| s.scope());
    if s.setup.of != of {
        s.setup = Ui { of, shown: s.setup.shown.take(), ..Ui::default() };
    }
    let now = s.setup_thread();
    if s.setup.shown != now {
        let was = std::mem::replace(&mut s.setup.shown, now.clone());
        if was.is_some() && s.open == was {
            s.shut_task();
        }
    }
    let Some(t) = now.filter(|_| s.open.is_none() && s.over.is_none() && s.top.is_empty()) else { return false };
    s.open_task(t);
    true
}

fn missing(p: &Project) -> &'static str {
    if p.is_git { "is a git repository with no commits yet" } else { "isn't a git repository yet" }
}

fn plain(s: &mut State) {
    let Some((host, id)) = s.unready().map(|p| (p.host_id.clone(), p.id.clone())) else { return };
    let payload = json!({ "id": id, "patch": { "use_worktrees": false } });
    action::run(s, &host, "projects.update", payload, |s| &mut s.setup.leaving, |_, _, _| {});
}

fn check(s: &mut State) {
    let Some((host, id)) = s.unready().map(|p| (p.host_id.clone(), p.id.clone())) else { return };
    // The host says what is new of the project by itself.
    action::run(s, &host, "projects.get", json!({ "id": id }), |s| &mut s.setup.checking, |_, _, _| {});
}

fn start(s: &mut State, _: &mut Tx) {
    if s.setup.starting.busy() {
        return;
    }
    let Some((host, id)) = s.unready().map(|p| (p.host_id.clone(), p.id.clone())) else { return };
    let payload = json!({ "id": id, "message": s.setup.message.text });
    action::run(s, &host, "projects.setupThread", payload, |s| &mut s.setup.starting, |_, _, _| {});
}

pub fn view(s: &State, p: &Project, width: f32, cx: &mut Cx<State>) -> El {
    // The host looks at the folder as it is asked for the project.
    let _seen = s.read(&p.host_id, "projects.get", json!({ "id": p.id }), Some(LOOK));
    let host = (s.board.hosts.len() > 1).then(|| s.host(&p.host_id)).flatten().map(|h| format!("{} · ", h.name)).unwrap_or_default();
    let path = text(format!("{host}{}", p.repo_path)).font(TextStyle::new(11.5, 400.0).mono()).color(theme::faint()).shrink().truncate_head();
    let name = text(p.name.clone()).role("heading").font(type_::TITLE).color(theme::fg()).truncate();
    let head = row()
        .key("setup/header")
        .w_full()
        .h(48.0)
        .px(20.0)
        .gap(10.0)
        .items_center()
        .child(ui::icon(&icons::FOLDER_GIT_2, 16.0, theme::muted()))
        .child(name)
        .child(path)
        .child(spacer().key("space"))
        .child(crate::project::opener(&p.host_id, &p.id));
    let u = &s.setup;
    let failed = [("setup/leave-error", &u.leaving), ("setup/start-error", &u.starting), ("setup/check-error", &u.checking)];
    let failed = failed.into_iter().filter_map(|(key, a)| a.error.as_ref().map(|why| (key, why)));
    let failed = failed.map(|(key, why)| {
        ui::error_bar(key, why, move |s: &mut State| {
            let u = &mut s.setup;
            for a in [&mut u.leaving, &mut u.starting, &mut u.checking] {
                a.error = None;
            }
        })
    });
    let body = match s.open.as_ref().filter(|_| s.stands() == Some(Stands::Whole)) {
        Some(t) => task::panel(s, t, width, cx).key("setup/thread").w(width).grow(1.0).min_h(0.0),
        None if s.setup_thread().is_some() => col().w_full().grow(1.0).center().child(ui::spinner(22.0, theme::accent())),
        None => form(s, p, width),
    };
    col().w(width).h_full().fill(theme::bg()).child(head).child(ui::line()).child(notice(s, p)).children(failed).child(body)
}

fn notice(s: &State, p: &Project) -> El {
    let of = |t: &&std::sync::Arc<huntaway_client::model::Task>| t.host_id == p.host_id && t.project_id.as_ref() == Some(&p.id) && t.kind == "task";
    let kept = match s.board.tasks.values().filter(of).count() {
        0 => String::new(),
        1 => " Its task is kept until then.".to_owned(),
        n => format!(" Its {n} tasks are kept until then."),
    };
    let lead = text(format!("The project's folder {}.", missing(p))).font(TextStyle::new(12.5, 500.0).lh(18.0)).color(theme::fg()).w_full().wrap();
    let said = format!(
        "Each task gets its own git worktree and branch, so its tasks wait until the folder is a git repository with a commit to branch from. \
         The board comes back once it is.{kept}"
    );
    let said = text(said).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::muted()).w_full().wrap();
    let look = Look { icon: Some(&icons::REFRESH_CW), busy: s.setup.checking.busy(), ..Look::default() };
    let again = ui::button("setup/check", "Check again", Kind::Ghost, look).help("Look at the folder again").on_press(check);
    let help = "Tasks work in the project's folder itself, one at a time. You can turn worktrees back on in the project's settings.";
    let look = Look { busy: s.setup.leaving.busy(), ..Look::default() };
    let without = ui::button("setup/without", "Use without worktrees", Kind::Secondary, look).help(help).on_press(plain);
    row()
        .key("setup/notice")
        .role("status")
        .w_full()
        .px(20.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        .fill(theme::amber().alpha(0.07))
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(ui::icon(&icons::GIT_BRANCH, 14.0, theme::amber()))
        .child(col().w(0.0).grow(1.0).gap(1.0).child(lead).child(said))
        .child(again)
        .child(without)
}

fn form(s: &State, p: &Project, width: f32) -> El {
    let said = format!(
        "{} {}. An agent can help: it looks at what's in the folder, makes it a git repository with a .gitignore for what shouldn't be committed, \
         makes the first commit and, if you want, puts it on GitHub. It asks you before anything that's hard to undo.",
        p.repo_path,
        missing(p)
    );
    let hint = "Anything it should know first? (optional) E.g. which files to leave out, the branch name, or the GitHub repository to use";
    let busy = s.setup.starting.busy();
    let field = ui::input(MESSAGE, "Anything it should know first?", hint, &s.setup.message)
        .min_h(84.0)
        .read_only(busy)
        .on_edit(|s: &mut State| &mut s.setup.message)
        .on_key_preview(|s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            let submits = k.key == Key::Enter && k.mods.cmd;
            if submits {
                start(s, tx);
            }
            submits
        });
    let go = ui::button("setup/start", "Start setup thread", Kind::Primary, Look { icon: Some(&icons::PLAY), busy, ..Look::default() }).on_press(start);
    let foot = row().w_full().items_center().gap(10.0).child(spacer()).child(text("Ctrl+Enter").font(type_::FAINT).color(theme::faint())).child(go);
    let card = col()
        .key("setup/form")
        .w((width - 48.0).min(560.0))
        .padding(20.0)
        .gap(12.0)
        .radius(12.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(text(format!("Get {} ready for worktrees", p.name)).role("heading").font(type_::TITLE).color(theme::fg()).w_full().wrap())
        .child(ui::prose(said))
        .child(composer::growing(field, 8.0, 240.0).key("message").w_full())
        .child(foot);
    ui::scroller("setup/scroll").grow(1.0).items_center().child(card.key("setup/card")).py(48.0)
}
