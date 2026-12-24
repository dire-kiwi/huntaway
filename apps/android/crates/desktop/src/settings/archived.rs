//! The projects that were taken off the board (apps/web/src/components/settings/ArchivedProjects.tsx).

use std::collections::HashSet;

use huntaway_client::logic::board::profile_names;
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::sidebar::{mark, profile_of};
use huntaway_client::model::Project;
use rune::{El, row, text};
use serde_json::json;

use super::{Heading, boxed, entry_line, faint, panel as page};
use crate::action::{self, Action};
use crate::icons;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

#[derive(Default)]
pub struct Ui {
    action: Action,
    /// The project that was last brought back: its mark and its name.
    last: Option<(String, String)>,
}

fn bring_back(s: &mut State, host: &str, id: &str, last: (String, String)) {
    s.settings.archived.last = Some(last);
    action::run(s, host, "projects.update", json!({ "id": id, "patch": { "archived": false } }), |s| &mut s.settings.archived.action, |_, _, _| {});
}

pub fn panel(s: &State) -> El {
    let ui = &s.settings.archived;
    let mut all: Vec<&Project> = s.board.archived.iter().collect();
    all.sort_by(|a, b| b.archived_at.cmp(&a.archived_at));
    let profiles = profile_names(&s.board.profiles).len() > 1;
    let hosts = s.board.profiles.iter().map(|p| &p.host_id).collect::<HashSet<_>>().len() > 1;
    let line = |p: &&Project| {
        let (host, id, last) = (p.host_id.clone(), p.id.clone(), (mark(p), p.name.clone()));
        let of = [
            profiles.then(|| profile_of(&s.board, &p.host_id, &p.profile_id).map(str::to_owned)).flatten(),
            hosts.then(|| s.host(&p.host_id).map(|h| h.name.clone())).flatten(),
            p.archived_at.as_ref().map(|at| format!("archived {}", time_ago(at, s.now))),
        ];
        let said = of.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let name = row()
            .gap(6.0)
            .child(text(p.name.clone()).font(type_::NAV).color(theme::fg()).shrink().truncate())
            .child(text(p.key.clone()).font(type_::NAV).color(theme::faint()));
        let look = Look { icon: Some(&icons::ARCHIVE_RESTORE), busy: ui.action.busy() && ui.last.as_ref() == Some(&last), disabled: false };
        let back = ui::button(format!("unarchive/{}", mark(p)), "Unarchive", Kind::Secondary, look)
            .on_press(move |s: &mut State| bring_back(s, &host, &id, last.clone()));
        entry_line(mark(p), name, Some(faint(said)), vec![back])
    };
    let none = || {
        entry_line("none".into(), faint("No archived projects. Archive one from its menu in the sidebar (right-click it) or its settings."), None, Vec::new())
    };
    let lines = if all.is_empty() { vec![none()] } else { all.iter().map(line).collect() };
    let why = ui.action.error.as_ref().zip(ui.last.as_ref()).map(|(why, (_, name))| ui::error_text(&format!("Unarchiving {name}: {why}")).key("why"));
    let heading = Heading {
        title: "Archived projects",
        about: "Projects taken off the board. Their tasks, worktrees and branches are kept.".into(),
        ..Heading::default()
    };
    page(heading, std::iter::once(boxed("archived", lines)).chain(why).collect())
}
