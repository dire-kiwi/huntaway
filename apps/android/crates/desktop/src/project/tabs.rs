//! The tabs whose fields are saved together (apps/web/src/components/settings/project/tabs.tsx).

use huntaway_client::logic::board::{STATUSES, status_label};
use huntaway_client::logic::modes::{MODES, mode_label};
use huntaway_client::logic::profiles::{configs_said, reviewer_said};
use huntaway_client::logic::sidebar::group_names;
use huntaway_client::logic::workflow::Workflow;
use huntaway_client::model::{Config, Reviewer, Status};
use rune::{El, col, row, text};
use serde::Deserialize;
use serde_json::json;

use super::{SCRIPTS, State, View, beside, faint, notice, set, shown};
use crate::form::{self, Named, Offers};
use crate::reads::Got;
use crate::reviewers::{self, List};
use crate::settings::{self, configs, field, group, help, profiles, refused};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, projects};

/// `MergedWorktreeResult`: what became of a done task's worktree.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Merged {
    task_id: String,
    number: u32,
    title: String,
    removed: bool,
    detail: String,
}

const CLEAN: &str = "project/clean";

/// The names a project's fields of this kind are kept by.
fn named_of<'a>(s: &'a mut State, key: &'static str) -> Option<&'a mut Named> {
    let own = super::own_text(s, shown(s)?, key);
    let ui = &mut s.project_page;
    ui.saved = false;
    Some(ui.named.entry(key).or_insert_with(|| Named::of(&own)))
}

/// Its own logins, once it has some.
fn own_configs(s: &mut State) -> Option<&mut Vec<String>> {
    let own = shown(s)?.claude_config_ids.clone();
    s.project_page.saved = false;
    s.project_page.configs.get_or_insert(own).as_mut()
}

fn own_list(s: &mut State, sums: bool) -> Option<&mut List> {
    let p = shown(s)?;
    let own = if sums { &p.summarizers } else { &p.reviewers };
    let own = (!own.is_empty()).then(|| List::of(sums, own));
    let ui = &mut s.project_page;
    ui.saved = false;
    if sums { &mut ui.summarizers } else { &mut ui.reviewers }.get_or_insert(own).as_mut()
}

fn whose(key: &str, what: &str, own: bool, then: fn(&mut State, bool)) -> El {
    let lines = vec![("profile".into(), format!("The profile's {what}")), ("own".into(), format!("This project's own {what}"))];
    form::select(key, &format!("Whose {what}"), lines, if own { "own" } else { "profile" }, move |s, id| {
        s.project_page.saved = false;
        then(s, id == "own");
    })
    .w_full()
}

fn half(el: El) -> El {
    col().w(0.0).grow(1.0).child(el)
}

fn two(key: &str, a: El, b: El) -> El {
    row().key(key.to_owned()).w_full().items_start().gap(14.0).child(half(a)).child(half(b))
}

impl View<'_> {
    pub(super) fn general(&self, moves: bool) -> Vec<El> {
        let p = self.p;
        let key = self.line("key", "Key", "").on_input_change(|s: &mut State, _: &mut rune::Tx| {
            // Whoever sets a key in small letters means the large ones.
            if let Some(edit) = super::edit_of(s, "key") {
                let (said, at) = (edit.text.to_uppercase(), (edit.anchor, edit.focus));
                if said != edit.text && said.len() == edit.text.len() {
                    edit.text = said;
                    edit.set_selection(at.0, at.1);
                }
            }
        });
        let changes = self.edit("key").text != p.key;
        let former = p.former_keys.iter().rev().map(String::as_str).collect::<Vec<_>>().join(", ");
        let former = if former.is_empty() { String::new() } else { format!(" ({former})") };
        let old = (changes || !p.former_keys.is_empty())
            .then(|| faint(format!("Task keys change with the key. Old ones still find their tasks{former}.")).key("old"));
        let name = form::field("Name", None, self.line("name", "Name", ""));
        let names = row().key("both").w_full().items_start().gap(14.0).child(half(name)).child(col().w(140.0).child(form::field("Key", None, key)));
        let own = Named::of(p.group_name.as_deref().unwrap_or_default());
        let lines = group_names(&self.s.board, p).into_iter().map(|g| (g.to_owned(), g.to_owned())).collect();
        let offers = Offers { key: "project/group_name", label: "Group", lines, none: "No group".into(), other: "Another group…", hint: "its name" };
        let of = form::named(offers, self.ui().named.get("group_name").unwrap_or(&own), std::rc::Rc::new(|s| named_of(s, "group_name")));
        let hint = (moves && self.ui().move_repo).then(|| format!("The folder moves here from {}. Stop the project's agents first.", p.repo_path));
        let mut path = vec![field(
            "Repository path",
            "Change it when the project's folder has moved: it must be the same repository, and task worktrees are reconnected to it. Or have the board move the folder there.",
            self.path("repo_path", "Repository path", ""),
        )];
        path.extend(hint.map(|h| form::note(&h).key("moves")));
        path.extend(moves.then(|| {
            let on = self.ui().move_repo;
            row()
                .key("move")
                .child(form::switch("project/move", "Move the folder there", on, true).on_press(move |s: &mut State| s.project_page.move_repo = !on))
        }));
        let scratch = form::input("project/scratch_path", "Scratch folder", "", &rune::TextEdit::new(&p.scratch_path)).font(form::MONO).read_only(true);
        let (gone, shelved) = (p.clone(), p.clone());
        let look = |glyph| Look { icon: Some(glyph), ..Look::default() };
        let archive = ui::button("project/archive", "Archive project", Kind::Secondary, look(&icons::ARCHIVE))
            .on_press(move |s: &mut State| projects::archive(s, &shelved));
        let delete = ui::button("project/delete", "Delete project", Kind::Danger, look(&icons::TRASH_2)).on_press(move |s: &mut State| super::remove(s, &gone));
        let danger = vec![
            beside(faint("Off the board until it's unarchived in Settings. Everything is kept."), archive),
            beside(faint("Deletes its tasks, their threads and their worktrees."), delete),
        ];
        vec![
            col().key("names").w_full().gap(6.0).child(names).children(old),
            field("Group", "Projects in a group are together on the sidebar, and the group has a board of all their tasks.", of),
            group("Folders", None, vec![col().key("path").w_full().gap(6.0).children(path), form::field("Scratch folder", None, scratch)]),
            group("Danger zone", None, danger),
        ]
    }

    pub(super) fn agents(&self) -> Vec<El> {
        let (s, p) = (self.s, self.p);
        let own = self.ui().configs.as_ref().unwrap_or(&p.claude_config_ids);
        let said = self.profile.map_or_else(String::new, |x| configs_said(&s.board.configs, x));
        let lines = vec![("profile".into(), format!("The profile's ({said})")), ("own".into(), "This project's own".to_owned())];
        let logins = form::select("project/configs/whose", "Agent configs", lines, if own.is_some() { "own" } else { "profile" }, |s, id| {
            let of = shown(s).and_then(|p| s.board.profiles.iter().find(|x| x.host_id == p.host_id && x.id == p.profile_id));
            let theirs = of.map(|x| x.claude_config_ids.clone()).unwrap_or_default();
            s.project_page.configs = Some((id == "own").then_some(theirs));
            s.project_page.saved = false;
        });
        let picker = own.as_ref().map(|ids| configs::picker(s, "project/configs", &p.host_id, ids, own_configs));
        let style_own = Named::of(p.output_style.as_deref().unwrap_or_default());
        let theirs = self.profile.and_then(|x| x.default_output_style.as_deref()).filter(|x| !x.is_empty()).unwrap_or("Claude Code's settings");
        let style = profiles::style_field(
            "project/output_style",
            self.ui().named.get("output_style").unwrap_or(&style_own),
            &format!("The profile's ({theirs})"),
            std::rc::Rc::new(|s| named_of(s, "output_style")),
        );
        let host = s.host(&p.host_id).and_then(|h| h.settings.default_permission_mode.as_deref()).unwrap_or("default");
        let mut modes = vec![(String::new(), format!("The host's default ({})", mode_label(host)))];
        modes.extend(MODES.iter().map(|(id, label, about)| ((*id).to_owned(), format!("{label}: {about}"))));
        let mode = form::select("project/permission_mode", "Permission mode", modes, self.value("permission_mode").as_str().unwrap_or_default(), |s, id| {
            set(s, "permission_mode", super::or_none(id));
        });
        let whose = self.profile.and_then(|x| x.github_account.clone()).filter(|a| !a.is_empty());
        let inherit = |active: Option<&str>| match (&whose, active) {
            (Some(own), _) => format!("The profile's ({own})"),
            (None, Some(active)) => format!("The profile's (gh's active account, {active})"),
            (None, None) => "The profile's (gh's active account)".to_owned(),
        };
        let account =
            profiles::github_field(s, "project/github_account", &p.host_id, self.value("github_account").as_str().unwrap_or_default(), inherit, |s, id| {
                set(s, "github_account", super::or_none(id));
            });
        vec![
            field(
                "Agent configs",
                "The configs new tasks pick from. With more than one, a new task asks which, starting with the default.",
                col().w_full().gap(8.0).child(logins.w_full()).children(picker),
            ),
            form::field("Model", None, self.line("model", "Model", "The profile's default")),
            field(
                "Output style",
                "How the project's Claude agents write their replies (Claude Code's /output-style), unless a task picks its own with /output-style. Review threads keep Claude Code's. Blank follows the profile.",
                style,
            ),
            field(
                "Permission mode",
                "What agents may do without asking. With Ask, tool approvals show in the thread and flag the task as needing attention.",
                mode.w_full(),
            ),
            field("GitHub account", "The account the project's agents act as on GitHub, through their gh tools.", account),
            self.toggle(
                "unlimited_agent_messages",
                "Let agents keep waking each other without you",
                "Normally, once agents have woken each other 3 times in a row by messages or tasks they start, the board stops them until you write to one. Turned on, there's no limit: they can keep waking each other, and using tokens, without you. With a task in another project, the limit goes only if that project has this on too. Agents can't change this setting.",
            ),
        ]
    }

    pub(super) fn worktrees(&self) -> Vec<El> {
        let p = self.p;
        let not_yet = (!p.is_git && self.is_on("use_worktrees"))
            .then(|| faint("The folder isn't a git repository yet. New tasks get worktrees once it is.").color(theme::amber_ink()).key("not-yet"));
        let on = form::switch("project/use_worktrees", "New tasks use their own git worktree", self.is_on("use_worktrees"), true);
        let now = self.is_on("use_worktrees");
        let on = row().key("on").child(on.on_press(move |s: &mut State| set(s, "use_worktrees", (!now).into())));
        let base = field("Base branch", "The branch new tasks' branches start from.", self.path("base_branch", "Base branch", "current HEAD"));
        let root = form::field("Worktrees folder", None, self.path("worktrees_root", "Worktrees folder", ""));
        let copies = field(
            "Files to copy",
            "Git-ignored files copied from the repository into each new worktree, before the setup script. One .gitignore-style pattern per line: .env at any depth, /.env only at the top. A .worktreeinclude in the repository is read too.",
            self.script("copy_files", "Files to copy", ".env\n/config/*.local.json", 92.0),
        );
        let links = field(
            "Folders to link",
            "Git-ignored folders linked into each new worktree instead of copied, one path per line. Changes made through a link change the original.",
            self.script("link_folders", "Folders to link", "node_modules\nmodels/cache", 92.0),
        );
        let sets_up = field(
            "Setup script",
            "Runs with bash in each new worktree, e.g. to install dependencies. Variables: $IA_REPO_PATH, $IA_WORKTREE_PATH, $IA_BRANCH, $IA_TASK_ID, $IA_TASK_NUMBER, $IA_PROJECT_KEY.",
            self.script("setup_script", "Setup script", "npm install", 112.0),
        );
        let tears = field(
            "Teardown script",
            "Runs in a worktree before it's removed, e.g. to stop dev servers or drop a database.",
            self.script("teardown_script", "Teardown script", "docker compose down", 72.0),
        );
        vec![
            col().key("own").w_full().gap(4.0).child(on).children(not_yet),
            two("where", base, root),
            group("New worktrees", None, vec![two("given", copies, links), sets_up]),
            group("Removing worktrees", None, vec![tears, self.clean()]),
        ]
    }

    fn clean(&self) -> El {
        let (host, id) = (self.p.host_id.clone(), self.p.id.clone());
        let look = Look { busy: settings::busy(self.s, CLEAN), ..Look::default() };
        let go = ui::button("project/clean", "Remove merged worktrees", Kind::Secondary, look).on_press(move |s: &mut State| {
            let of = s.project_page.of.clone();
            settings::act(s, CLEAN, &host, "projects.removeMergedWorktrees", json!({ "id": id }), move |s, answer, _| {
                if let Some(all) = answer.filter(|_| s.project_page.of == of) {
                    s.project_page.merged = serde_json::from_value(all).ok();
                }
            });
        });
        let about = "Removes the worktrees of done tasks whose work is merged and that have nothing uncommitted or untracked. The tasks and their branches are kept, and a worktree is set up again if its task's agent runs again.";
        let done = self.ui().merged.as_ref();
        let said = done.map(|all| {
            let removed = all.iter().filter(|m| m.removed).count();
            let said = if all.is_empty() { "No done tasks have worktrees.".to_owned() } else { format!("Removed {removed}, kept {}.", all.len() - removed) };
            text(said).key("done").role("status").font(type_::SMALL).color(theme::muted())
        });
        let line = |m: &Merged| {
            let (did, ink) = if m.removed { (format!("removed, {}", m.detail), theme::muted()) } else { (format!("kept: {}", m.detail), theme::amber_ink()) };
            row()
                .key(m.task_id.clone())
                .w_full()
                .gap(8.0)
                .child(text(format!("{}-{}", self.p.key, m.number)).font(type_::KEY).color(theme::faint()))
                .child(text(m.title.clone()).font(type_::SMALL).color(theme::fg()).w(0.0).grow(1.0).truncate())
                .child(text(did.clone()).font(type_::SMALL).color(ink).max_w(300.0).truncate().help(did))
        };
        let list = done.filter(|all| !all.is_empty()).map(|all| col().key("results").w_full().gap(4.0).children(all.iter().map(line)));
        let first = row().w_full().items_center().gap(6.0).child(go).child(help("Remove merged worktrees", about)).children(said);
        col().key("clean").w_full().gap(8.0).child(first).children(refused(self.s, CLEAN)).children(list)
    }

    /// What the project's workflows have to do with its reviews.
    fn workflows_note(&self) -> Option<El> {
        let got: Got<Vec<Workflow>> = self.s.read_as(&self.p.host_id, "workflows.list", json!({ "project_id": self.p.id }), None);
        let all: Vec<&Workflow> = got.is().map(|all| all.iter().filter(|w| w.enabled).collect()).unwrap_or_default();
        let names = |all: &[&Workflow]| all.iter().map(|w| format!("\"{}\"", w.name)).collect::<Vec<_>>().join(", ");
        if self.p.use_workflows {
            let reviews: Vec<&Workflow> = all.into_iter().filter(|w| w.graph.reviews()).collect();
            let which = match reviews.len() {
                0 => "None that's on has agent steps in In review: start one from Review and summarise, or From the Review tab.".to_owned(),
                n => format!("{} {} agent steps in In review.", names(&reviews), if n == 1 { "has" } else { "have" }),
            };
            let about = "Its tasks don't have the board's own Review tab or summary either: a workflow's agent steps show their output in tabs of their own (a step with the tab Review gives tasks a Review tab). They all come back if the project stops using workflows, in its Workflows tab.";
            let said = format!("This project uses workflows, so their steps review and summarise its tasks, not settings here. {which}");
            return Some(notice("workflows", said, help("Reviews with workflows", about)));
        }
        let runs = if all.len() == 1 { "runs" } else { "run" };
        let about = "Turn on Use workflows instead of the board's default in the Workflows tab for tasks moving across the board to start them, in place of these settings.";
        (!all.is_empty()).then(|| notice("workflows", format!("{} only {runs} when run from a task.", names(&all)), help("Workflows run by hand", about)))
    }

    fn sum_said(r: &Reviewer, configs: &[&Config]) -> String {
        r.name.iter().filter(|n| !n.is_empty()).cloned().chain([reviewer_said(r, configs)]).collect::<Vec<_>>().join(" · ")
    }

    /// Who does it: the profile's, or the project's own in a list.
    fn who(&self, sums: bool) -> El {
        let (s, p) = (self.s, self.p);
        let configs: Vec<&Config> = s.board.configs.iter().filter(|c| c.host_id == p.host_id).collect();
        let own = if sums { &p.summarizers } else { &p.reviewers };
        let saved = (!own.is_empty()).then(|| List::of(sums, own));
        let edited = if sums { &self.ui().summarizers } else { &self.ui().reviewers };
        let list = edited.as_ref().unwrap_or(&saved);
        let (key, what) = if sums { ("project/summarizers", "summarizers") } else { ("project/reviewers", "reviewers") };
        let picks: fn(&mut State, bool) = if sums { |s, own| pick_who(s, true, own) } else { |s, own| pick_who(s, false, own) };
        let whose = whose(&format!("{key}/whose"), what, list.is_some(), picks);
        let more = if let Some(list) = list {
            let told = self.edit("review_prompt").text.clone();
            let extras = reviewers::extras(s, &p.host_id, Some(&p.id), (!sums).then_some(told.as_str()));
            let model = self.edit("model").text.clone();
            let inherits = [Some(model.trim()), self.profile.and_then(|x| x.default_model.as_deref())];
            let at: fn(&mut State) -> Option<&mut List> = if sums { |s| own_list(s, true) } else { |s| own_list(s, false) };
            reviewers::Place { key, host: &p.host_id, configs: &configs, inherits: &inherits, extras: extras.as_ref(), list: at }.view(s, list)
        } else {
            let theirs = theirs(self.profile, sums);
            let said = |r: &Reviewer| if sums { Self::sum_said(r, &configs) } else { reviewer_said(r, &configs) };
            faint(theirs.iter().map(said).collect::<Vec<_>>().join("; ")).key("theirs")
        };
        col().w_full().gap(6.0).child(whose).child(more)
    }

    pub(super) fn review(&self) -> Vec<El> {
        let mut all: Vec<El> = self.workflows_note().into_iter().collect();
        if self.p.use_workflows {
            return all;
        }
        all.push(self.toggle(
            "auto_review",
            "Review each task's changes when its agent finishes",
            "A reviewer agent checks the changes in its own thread while the task stays in In progress, and sends serious issues back to the task's agent to fix. Once the review passes, the task moves to In review.",
        ));
        all.push(field(
            "Fix rounds",
            "How many times in a row a review's serious issues go back to the agent to fix. After that, the task moves to Needs attention.",
            self.line("review_rounds", "Fix rounds", "0 to 20").w(80.0),
        ));
        all.push(field(
            "Reviewers",
            "Each reviews in a thread of its own, with its own agent, instructions and skills. Once they've all finished, their serious issues go to the task's agent together.",
            self.who(false),
        ));
        let sums = field(
            "Summarizers",
            "The agents that write the summaries, each in a thread of its own. Give them different skills or prompts to compare them. A quick, cheap model is usually enough.",
            self.who(true),
        );
        let auto = self.toggle(
            "auto_summary",
            "Summarise each task's changes once its review passes",
            "An agent writes a summary of what changed in its own thread, which shows folded at the bottom of the task's thread. Summarise now, in that summary, writes one at any time.",
        );
        all.push(group("Summaries", None, vec![auto, sums]));
        all
    }

    pub(super) fn pull_requests(&self) -> Vec<El> {
        let watches = form::lines(&[
            ("off", "Off"),
            ("failures", "Failed checks and conflicts wake the agent"),
            ("all", "Failed checks, conflicts, comments and reviews wake the agent"),
        ]);
        let now = self.value("watch_pull_requests").as_str().unwrap_or_default();
        let watch =
            form::select("project/watch_pull_requests", "Watch pull requests in review", watches, now, |s, id| set(s, "watch_pull_requests", id.into()));
        let merging = vec![
            self.inherits(
                "require_pr_approval",
                "Require GitHub approval",
                "A task can only move to Ready for merge once its pull request has an approving review on GitHub, and none asking for changes. Tasks that get no pull request aren't held.",
                self.profile.is_some_and(|x| x.require_pr_approval),
                ["Require an approving review", "No review needed"],
            ),
            self.inherits(
                "merge_approval",
                "Approve merges",
                "When a task moves to Ready for merge, its agent first summarizes what will be merged, and merges only once you approve in its thread. Denied, the task goes back to In review.",
                self.profile.is_some_and(|x| x.merge_approval),
                ["Approve each merge first", "Merge without asking"],
            ),
            self.toggle(
                "done_when_merged",
                "Move a task to Done when its pull request is merged on GitHub",
                "Checked every few minutes for tasks in In review or Needs attention. A merged one's worktree is removed too, if nothing in it would be lost; one closed without merging moves its task to Needs attention.",
            ),
        ];
        vec![
            self.toggle(
                "pull_requests",
                "Open a pull request for each task",
                "When the repository is on GitHub, a task's agent pushes its branch and opens a pull request before it finishes. Turned off, agents don't push or open one unless you ask, whatever the project's own instructions say.",
            ),
            field(
                "Watch pull requests in review",
                "While a task is in In review, the board reads its pull request every couple of minutes and sends its agent what's new, which starts its turn. Comments and reviews count only from people who can push to the repository, not from bots or the agents' own GitHub account.",
                watch.w_full(),
            ),
            field(
                "Pull request previews",
                "Where each task's pull request is previewed, with {pr} for its number. The task's card links to it while it's in In review. A preview URL set by hand stays.",
                self.line("pr_preview_url", "Pull request previews", "https://pr{pr}.example.com/"),
            ),
            group("Merging", None, merging),
        ]
    }

    pub(super) fn scripts(&self) -> Vec<El> {
        let any = field(
            "Any column",
            "Runs on every move, before the column's own script.",
            self.script("status_script", "Any column", "notify-send \"$IA_TASK_KEY moved to $IA_NEW_STATUS\"", 56.0),
        );
        let one = |status: &Status| {
            let label = status_label(*status);
            let id = json!(status);
            let key = format!("{SCRIPTS}{}", id.as_str().unwrap_or_default());
            form::field(label, None, self.script(&key, label, &format!("Runs when a task moves to {label}"), 56.0))
        };
        std::iter::once(any).chain(STATUSES.iter().map(one)).collect()
    }
}

/// The profile's, or the one there is when it has none.
fn theirs(profile: Option<&huntaway_client::model::Profile>, sums: bool) -> Vec<Reviewer> {
    let of = profile.map(|x| if sums { &x.summarizers } else { &x.reviewers }).filter(|all| !all.is_empty());
    of.cloned().unwrap_or_else(|| vec![Reviewer::default()])
}

/// Its own start as the profile's.
fn pick_who(s: &mut State, sums: bool, own: bool) {
    let of = shown(s).and_then(|p| s.board.profiles.iter().find(|x| x.host_id == p.host_id && x.id == p.profile_id));
    let list = own.then(|| List::of(sums, &theirs(of, sums)));
    let ui = &mut s.project_page;
    *if sums { &mut ui.summarizers } else { &mut ui.reviewers } = Some(list);
}
