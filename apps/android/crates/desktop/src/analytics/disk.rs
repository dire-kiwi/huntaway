//! What projects take up on disk, and getting some of it back (apps/web/src/components/settings/DiskUsage.tsx).

use huntaway_client::logic::analytics::disk::{Disk, PARTS, Project, Removed, bytes};
use huntaway_client::logic::analytics::{grouped, plural};
use rune::{Color, El, el, row, spacer, text};
use serde_json::{Value, json};

use super::parts::{Table, boxed, cell, dim, empty, fold, left, legend, opens, pale, right, section, swatch, tile, tiles, title, wide};
use crate::confirm::{self, Confirm};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui;

pub const METHOD: &str = "analytics.diskUsage";

/// What became of the worktrees that were to go.
#[derive(Default)]
pub struct Reclaimed {
    /// The projects that haven't answered yet.
    pub left: usize,
    /// The key of the task, what became of it, and what that freed.
    all: Vec<(String, Removed, f64)>,
    errors: Vec<String>,
}

/// Asks whether the merged worktrees of done tasks are to go.
pub fn ask(s: &mut State, projects: Vec<Project>) {
    let many = plural(projects.len(), "project");
    let body = format!(
        "Removes the worktrees of done tasks in {many} whose work is merged and that have no uncommitted or untracked files (ignored files, such as build output, go with them). The tasks and branches are kept, and a task's worktree is set up again if its agent runs again.\n\nWorktrees that aren't merged, or that have changes in them, are left alone and listed with the reason."
    );
    let then = Box::new(move |s: &mut State, _: Value| reclaim(s, &projects));
    confirm::ask(s, Confirm { title: "Reclaim space".into(), body, does: "Reclaim space", host: String::new(), method: "", payload: Value::Null, then });
}

fn reclaim(s: &mut State, projects: &[Project]) {
    let Some(client) = s.client.clone() else { return };
    s.analytics.reclaimed = Some(Reclaimed { left: projects.len(), ..Reclaimed::default() });
    for p in projects {
        let p = p.clone();
        let call = client.call(&p.host, "projects.removeMergedWorktrees", json!({ "id": p.id }));
        s.when(call, move |s, answer, _| {
            let Some(r) = &mut s.analytics.reclaimed else { return };
            r.left = r.left.saturating_sub(1);
            match answer.map(|all| serde_json::from_value::<Vec<Removed>>(all).unwrap_or_default()) {
                Ok(all) => r.all.extend(all.into_iter().map(|one| {
                    let freed = p.worktrees.iter().find(|w| w.task_id.as_ref() == Some(&one.task_id)).map_or(0.0, |w| w.size.bytes);
                    (format!("{}-{}", p.key, one.number), one, freed)
                })),
                Err(why) => r.errors.push(format!("{}: {}", p.name, why.text)),
            }
            if r.left == 0 {
                s.reread(&[METHOD]);
            }
        });
    }
}

fn became(r: &Reclaimed) -> El {
    let removed = || r.all.iter().filter(|(_, one, _)| one.removed);
    let freed: f64 = removed().map(|(.., n)| n).sum();
    let said = match (r.left, r.all.len()) {
        (1.., _) => "Removing merged worktrees…".to_owned(),
        (_, 0) if r.errors.is_empty() => "No done tasks have worktrees.".into(),
        (_, all) if freed > 0.0 => format!("Removed {}, kept {}, freeing {}", removed().count(), all - removed().count(), bytes(freed)),
        (_, all) => format!("Removed {}, kept {}", removed().count(), all - removed().count()),
    };
    let shut = ui::button("reclaimed/dismiss", "Dismiss", ui::Kind::Ghost, ui::Look { disabled: r.left > 0, ..ui::Look::default() }).h(24.0);
    let head = row().w_full().items_center().child(cell(said)).child(spacer()).child(shut.on_press(|s: &mut State| s.analytics.reclaimed = None));
    let line = |(key, one, freed): &(String, Removed, f64)| {
        let (ink, did) = if one.removed { (theme::green(), format!("removed, {}", bytes(*freed))) } else { (theme::faint(), format!("kept: {}", one.detail)) };
        row()
            .key(format!("reclaimed/{}", one.task_id))
            .w_full()
            .gap(8.0)
            .child(text(key.clone()).font(type_::KEY).color(ink))
            .child(text(one.title.clone()).font(type_::SMALL).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .child(text(did.clone()).font(type_::SMALL).color(theme::faint()).max_w(420.0).truncate().help(did))
    };
    let body = std::iter::once(head).chain(r.errors.iter().map(|why| ui::error_text(why))).chain(r.all.iter().map(line));
    boxed(body).key("reclaimed").role("status").px(12.0).py(8.0).gap(4.0)
}

pub fn view(s: &State, disk: Option<&Disk>, width: f32) -> Vec<El> {
    let mut out: Vec<El> = s.analytics.reclaimed.iter().map(became).collect();
    if let Some(d) = disk {
        out.extend([sums(d, width), bars(&d.projects, width)]);
        out.extend((!d.projects.is_empty()).then(|| folders(s, d, width)));
    }
    out
}

fn sums(d: &Disk, width: f32) -> El {
    let sum = |of: fn(&Project) -> f64| d.projects.iter().map(of).sum::<f64>();
    let trees = || d.projects.iter().flat_map(|p| &p.worktrees);
    let spare = || trees().filter(|w| w.spare());
    let mut total = tile("Total", bytes(sum(Project::total) + d.scratch + d.runs), format!("{}, scratch included", plural(d.projects.len(), "project")));
    total.hero = true;
    let runs = if d.databases > 0.0 { format!("Output and logs; the database takes {}", bytes(d.databases)) } else { "Output and logs".into() };
    let all = vec![
        total,
        tile("Repositories", bytes(sum(|p| p.parts()[0])), format!("{} of it in .git", bytes(sum(|p| p.git.map_or(0.0, |g| g.bytes))))),
        tile("Worktrees", bytes(sum(|p| p.parts()[1])), plural(trees().count(), "worktree")),
        tile("Agent runs", bytes(sum(|p| p.runs.bytes) + d.runs), runs),
        tile("Reclaimable", bytes(spare().map(|w| w.size.bytes).sum()), format!("{} of done tasks or no task", plural(spare().count(), "worktree"))),
    ];
    tiles(all, width)
}

fn bars(projects: &[Project], width: f32) -> El {
    let head = title("By project");
    if projects.is_empty() {
        return section("bars", head, [empty("No projects")]);
    }
    let most = projects.iter().map(Project::total).fold(1.0, f64::max);
    let room = width - 34.0 - 160.0 - 72.0 - 24.0;
    let line = |p: &Project| {
        let (parts, color) = (p.parts(), Color::srgb(p.color));
        let mut tip = vec![p.name.clone()];
        tip.extend(PARTS.iter().zip(parts).map(|((said, _), n)| format!("{said}  {}", bytes(n))));
        tip.push(format!("In all  {}", bytes(p.total())));
        let tip = tip.join("\n");
        let blocks = PARTS
            .iter()
            .zip(parts)
            .filter(|(_, n)| *n > 0.0)
            .map(|((_, alpha), n)| el().h(14.0).w((room * (n / most) as f32 - 2.0).max(2.0)).fill(color.alpha(*alpha)));
        row()
            .key(format!("bar/{}/{}", p.host, p.id))
            .role("img")
            .label(tip.clone())
            .help(tip)
            .w_full()
            .h(22.0)
            .gap(12.0)
            .items_center()
            .radius(3.0)
            .hover(theme::hover())
            .child(text(p.name.clone()).font(type_::SMALL).color(theme::muted()).w(160.0).truncate())
            .child(row().w(0.0).grow(1.0).gap(2.0).children(blocks))
            .child(row().w(72.0).child(spacer()).child(text(bytes(p.total())).font(type_::SMALL).color(theme::fg())))
    };
    let grey = theme::fg();
    let foot = legend(PARTS.map(|(said, alpha)| (grey.alpha(alpha * 0.8), said.to_owned(), "")), "in each project's colour");
    section("bars", head, [boxed(projects.iter().map(line)).padding(16.0).gap(4.0).child(foot)])
}

fn folders(s: &State, d: &Disk, width: f32) -> El {
    let mut table = Table::new("table", vec![wide("Folder"), left("Task status", 140.0), right("Files", 96.0), right("Size", 96.0)]);
    let hosts = d.projects.iter().any(|p| p.host != d.projects[0].host);
    for p in &d.projects {
        let id = format!("disk/{}/{}", p.host, p.id);
        // The only one is open until it is shut.
        let open = (d.projects.len() == 1) != s.analytics.folded.contains(&id);
        let name = row()
            .w(0.0)
            .grow(1.0)
            .gap(8.0)
            .items_center()
            .child(fold(open))
            .child(swatch(p.color))
            .child(cell(p.name.clone()))
            .children(hosts.then(|| pale(format!("on {}", p.host_name))))
            .child(pale(plural(p.worktrees.len(), "worktree")));
        let line = table.line(id.clone(), vec![name, pale(""), dim(grouped(p.files())), cell(bytes(p.total()))]);
        table.push(opens(line, &p.name).expanded(open).on_press(move |s: &mut State| {
            if !s.analytics.folded.remove(&id) {
                s.analytics.folded.insert(id.clone());
            }
        }));
        if open {
            within(&mut table, p);
        }
    }
    for (said, n) in [("Group tasks and old scratch chats", d.scratch), ("Agent runs of group tasks and scratch chats", d.runs)] {
        if n > 0.0 {
            let line = table.line(format!("rest/{said}"), vec![row().pl(22.0).child(dim(said)), pale(""), pale(""), cell(bytes(n))]);
            table.push(line);
        }
    }
    section("folders", title("Projects and worktrees"), [table.view(width)])
}

/// The folders of one project.
fn within(table: &mut Table, p: &Project) {
    let key = |what: &str| format!("folder/{}/{what}", p.id);
    let mono = |said: &str| text(said.to_owned()).font(type_::KEY).color(theme::faint()).shrink().truncate();
    let under = || row().w(0.0).grow(1.0).pl(22.0).gap(8.0).items_center();
    let git = p.git.map(|g| pale(format!("· {} in .git", bytes(g.bytes))));
    let name = under().child(cell("Repository")).child(mono(&p.path)).children(git);
    let (files, size) = p.repo.map_or((pale(""), pale("Missing")), |r| (dim(grouped(r.files)), cell(bytes(r.bytes))));
    let line = table.line(key("repo"), vec![name, pale(""), files, size]).fill(theme::bg()).help(p.path.clone());
    table.push(line);
    for w in &p.worktrees {
        let title = w.title.as_deref().filter(|t| !t.is_empty()).unwrap_or("Untitled");
        let name = if w.task_id.is_some() { under().child(mono(&p.key_of(w))).child(cell(title)) } else { under().child(mono(w.name())) };
        let status = if w.spare() { pale(w.status_said()) } else { dim(w.status_said()) };
        let line = table.line(key(&w.path), vec![name, status, dim(grouped(w.size.files)), cell(bytes(w.size.bytes))]).fill(theme::bg()).help(w.path.clone());
        table.push(match &w.task_id {
            Some(id) => {
                let who = TaskRef { host: p.host.clone(), id: id.clone() };
                opens(line, title).on_press(move |s: &mut State| s.open_task(who.clone()))
            }
            None => line,
        });
    }
    for (said, size) in [("Agent runs' output and logs", p.runs), ("Scratch folder and project data", p.other)] {
        if size.bytes > 0.0 {
            let line = table.line(key(said), vec![under().child(dim(said)), pale(""), dim(grouped(size.files)), cell(bytes(size.bytes))]);
            table.push(line.fill(theme::bg()));
        }
    }
}

/// What the sizes are, and what there is to know of each host's disk.
pub fn notes(d: Option<&Disk>, whole: bool) -> Vec<String> {
    let mut said = "Sizes are the space files take up on disk, as du counts them. Worktrees share their repository's .git folder, which counts toward the repository. Worktrees of done tasks, and worktrees of a project's repository in its worktrees folder that no task on the host has, can usually go: Reclaim space removes the merged, clean worktrees of done tasks, or remove a task's worktree from its details. Agent runs are the folders with each run's output and logs, which a host removes some days after the run ends, and with its task.".to_owned();
    if !whole {
        said.push_str(" A host's database and its backups hold every profile's data, so they're counted under All.");
    }
    std::iter::once(said).chain(d.into_iter().flat_map(|d| d.hosts.clone())).collect()
}
