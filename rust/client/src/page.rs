//! What the page shows of the board outside it (apps/web/src/activeProfile.ts, layout/notifier.ts's count and
//! state/notify.ts's `attentionCount`): the profile the sidebar lists, the window's title, and the count of tasks that
//! need attention on the tab's icon. Pure; rust/web puts them on the page.

use huntaway_protocol::domain::{Project, Task, TaskKind};

use crate::board::{Board, HostItem};
use crate::route::Route;
use crate::storage::{ACTIVE_PROFILE, Store, pinned_projects, profile_places};

/// The profile the sidebar lists: the one picked last (`saved`), or the first if that's gone; `needs` names the
/// profile the open page needs instead, given that one.
pub fn active_profile(
    names: &[String],
    saved: Option<&str>,
    needs: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let current = match saved {
        Some(s) if names.iter().any(|n| n == s) => s.to_owned(),
        _ => names.first()?.clone(),
    };
    match needs(&current) {
        Some(want) if names.contains(&want) => Some(want),
        _ => Some(current),
    }
}

/// The board's profile names, merged by name across hosts as the sidebar merges them, in order.
pub fn profile_names(board: &Board) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for p in board.profiles.iter() {
        if !names.contains(&p.name) {
            names.push(p.name.clone());
        }
    }
    names
}

/// The name of profile `profile_id` on `host`.
fn profile_name(board: &Board, host: &str, profile_id: &str) -> Option<String> {
    board
        .profiles
        .iter()
        .find(|p| &*p.host_id == host && p.id == profile_id)
        .map(|p| p.name.clone())
}

/// Whether `t` is one of group `name`'s own tasks on `host` (projectGroups.ts's `inGroup`).
fn in_group(t: &HostItem<Task>, host: &str, name: &str) -> bool {
    &*t.host_id == host
        && t.kind == TaskKind::Task
        && t.project_id.is_none()
        && t.group_name.as_deref() == Some(name)
}

/// The projects page `route` (with `task` open on a task's page) shows (`openProjectsAt`).
fn open_projects_at<'a>(
    board: &'a Board,
    route: &Route,
    task: Option<&HostItem<Task>>,
) -> Vec<&'a HostItem<Project>> {
    match route {
        Route::Board { project_id }
        | Route::ProjectSettings { project_id, .. }
        | Route::Images { project_id }
        | Route::Learn { project_id, .. } => board
            .projects
            .iter()
            .filter(|p| &p.id == project_id)
            .collect(),
        Route::Group { host_id, group } => board
            .projects
            .iter()
            .filter(|p| &*p.host_id == host_id && p.group_name.as_deref() == Some(group))
            .collect(),
        _ => match task.and_then(|t| t.project_id.as_ref().map(|id| (t, id))) {
            Some((t, id)) => board
                .projects
                .iter()
                .filter(|p| p.host_id == t.host_id && &p.id == id)
                .collect(),
            None => vec![],
        },
    }
}

/// The profile page `route` needs instead of `current` (`needsAt`): a profile's own pages that profile; a project the
/// sidebar wouldn't list under `current` (not its, nor pinned, `pinned` being `<host>:<id>`), its own profile; a group
/// `current` has no project nor group task in, its first project's (or group task's) profile.
pub fn needs_at(
    board: &Board,
    pinned: &[String],
    route: &Route,
    task: Option<&HostItem<Task>>,
    current: &str,
) -> Option<String> {
    if let Route::Profile { profile }
    | Route::Assistant { profile }
    | Route::ProfileLearn { profile, .. } = route
    {
        return Some(profile.clone());
    }
    let open = open_projects_at(board, route, task);
    let of = |p: &HostItem<Project>| profile_name(board, &p.host_id, &p.profile_id);
    let listed = open.iter().any(|p| {
        of(p).as_deref() == Some(current) || pinned.contains(&format!("{}:{}", p.host_id, p.id))
    });
    if let Route::Group { host_id, group } = route {
        let owners: Vec<String> = board
            .tasks
            .values()
            .filter(|t| in_group(t, host_id, group))
            .filter_map(|t| profile_name(board, &t.host_id, &t.profile_id))
            .collect();
        if listed || owners.iter().any(|o| o == current) {
            return None;
        }
        return match open.first() {
            Some(p) => of(p),
            None => owners.into_iter().next(),
        };
    }
    match open.first() {
        Some(p) if !listed => of(p),
        _ => None,
    }
}

/// The active profile for `route` (`useActiveProfile`'s `active`): the one picked last, unless the page needs another
/// ([`needs_at`]).
pub fn active_for(board: &Board, store: &Store, route: &Route) -> Option<String> {
    let names = profile_names(board);
    let saved = ACTIVE_PROFILE.get(store);
    let pinned = pinned_projects().get(store);
    let task = match route {
        Route::Task { task_id } => board.tasks.get(task_id),
        _ => None,
    };
    active_profile(&names, saved.as_deref(), |current| {
        needs_at(board, &pinned, route, task, current)
    })
}

/// Whether the page open (`route`) is where profile `active` is, to keep it as the page it was last on (HE-64): a
/// profile's own pages, a project's or a group's once the board has them, and a plugin's.
pub fn is_place(board: &Board, route: &Route, active: &str) -> bool {
    match route {
        Route::Profile { profile }
        | Route::Assistant { profile }
        | Route::ProfileLearn { profile, .. } => profile == active,
        Route::Board { .. }
        | Route::ProjectSettings { .. }
        | Route::Images { .. }
        | Route::Learn { .. } => !open_projects_at(board, route, None).is_empty(),
        Route::Group { .. } => board.loaded,
        Route::Plugin { .. } => true,
        _ => false,
    }
}

/// Keeps `url` (a path and query, without a task dialog) as the page `profile` was last on.
pub fn save_place(store: &Store, profile: &str, url: &str) {
    let mut places = profile_places().get(store);
    if places.get(profile).map(String::as_str) == Some(url) {
        return;
    }
    places.insert(profile.to_owned(), url.to_owned());
    profile_places().set(store, &places);
}

/// Where switching to profile `name` goes (`switchTo`): another profile's kept page, where that still keeps it on it
/// (a project since unpinned, moved or deleted doesn't), else its board; the profile already on (`active`), its board.
pub fn switch_target(board: &Board, store: &Store, name: &str, active: Option<&str>) -> String {
    let board_url = crate::route::href(&Route::Profile {
        profile: name.to_owned(),
    });
    if Some(name) == active {
        return board_url;
    }
    let Some(kept) = profile_places().get(store).get(name).cloned() else {
        return board_url;
    };
    let path = kept.split('?').next().unwrap_or_default();
    let r = crate::route::parse(path);
    if let Route::Board { project_id } | Route::ProjectSettings { project_id, .. } = &r
        && !board.projects.iter().any(|p| &p.id == project_id)
    {
        return board_url;
    }
    let names = profile_names(board);
    let pinned = pinned_projects().get(store);
    let keeps = active_profile(&names, Some(name), |current| {
        needs_at(board, &pinned, &r, None, current)
    })
    .as_deref()
        == Some(name);
    if keeps { kept } else { board_url }
}

/// How many tasks need attention: the count on the tab.
pub fn attention_count(board: &Board) -> usize {
    board
        .tasks
        .values()
        .filter(|t| {
            t.kind == huntaway_protocol::domain::task::TaskKind::Task
                && t.status.as_str() == "needs_attention"
        })
        .count()
}

/// Whether the tab shows that count (`ia.notifications`'s `count`, on unless turned off).
pub fn shows_count(store: &Store) -> bool {
    store
        .raw("ia.notifications")
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("count").and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

/// The window's title: the active profile's name where there are several, and the count of tasks that need attention.
pub fn title(board: &Board, active: Option<&str>, count: usize) -> String {
    let base = match active {
        Some(p) if profile_names(board).len() > 1 => format!("{p} · Huntaway"),
        _ => "Huntaway".to_owned(),
    };
    if count > 0 {
        format!("({count}) {base}")
    } else {
        base
    }
}

/// The badge drawn on the tab's icon for `count`.
pub fn badge_label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn picks_the_active_profile_as_the_sidebar_does() {
        let n = names(&["Work", "Home"]);
        assert_eq!(
            active_profile(&n, Some("Home"), |_| None).as_deref(),
            Some("Home")
        );
        assert_eq!(
            active_profile(&n, Some("Gone"), |_| None).as_deref(),
            Some("Work")
        );
        assert_eq!(
            active_profile(&n, None, |_| Some("Home".into())).as_deref(),
            Some("Home")
        );
        // A page that needs a profile there isn't keeps the current one.
        assert_eq!(
            active_profile(&n, Some("Home"), |_| Some("Nobody".into())).as_deref(),
            Some("Home")
        );
        assert_eq!(active_profile(&[], None, |_| None), None);
    }

    #[test]
    fn titles_the_window() {
        let board = Board::default();
        assert_eq!(title(&board, Some("Work"), 0), "Huntaway");
        assert_eq!(title(&board, None, 3), "(3) Huntaway");
        assert_eq!(badge_label(120), "99+");
        let store = Store::memory();
        assert!(shows_count(&store));
        store.set_raw(
            "ia.notifications",
            Some("{\"mode\":\"off\",\"count\":false}"),
        );
        assert!(!shows_count(&store));
    }
}
