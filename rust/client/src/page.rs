//! What the page shows of the board outside it (apps/web/src/activeProfile.ts, layout/notifier.ts's count and
//! state/notify.ts's `attentionCount`): the profile the sidebar lists, the window's title, and the count of tasks that
//! need attention on the tab's icon. Pure; rust/web puts them on the page.

use crate::board::Board;
use crate::route::Route;
use crate::storage::{ACTIVE_PROFILE, Store};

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

/// The active profile for `route`: a profile's own pages need that profile; a project's board, its project's.
pub fn active_for(board: &Board, store: &Store, route: &Route) -> Option<String> {
    let names = profile_names(board);
    let saved = ACTIVE_PROFILE.get(store);
    active_profile(&names, saved.as_deref(), |_| match route {
        Route::Profile { profile }
        | Route::Assistant { profile }
        | Route::ProfileLearn { profile, .. } => Some(profile.clone()),
        Route::Board { project_id }
        | Route::ProjectSettings { project_id, .. }
        | Route::Learn { project_id, .. } => {
            let project = board.projects.iter().find(|p| &p.id == project_id)?;
            board
                .profiles
                .iter()
                .find(|p| p.host_id == project.host_id && p.id == project.profile_id)
                .map(|p| p.name.clone())
        }
        _ => None,
    })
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
