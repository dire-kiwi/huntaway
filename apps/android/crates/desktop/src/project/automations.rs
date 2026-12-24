//! What a project does by itself (`ProjectAutomations` of apps/web/src/components/settings/Automations.tsx).

use huntaway_client::logic::automations::{Automation, Does};
use huntaway_client::model::Project;
use rune::{El, Tx};

use super::State;
use crate::automations::{self, Owner, Said};
use crate::icons;
use crate::reads::Got;
use crate::settings::{boxed, faint};
use crate::theme;
use crate::ui::{self, Kind, Look};

/// What one does, on a line.
fn detail(s: &State, p: &Project, a: &Automation) -> String {
    match &a.action {
        Does::CreateTask { title, model, effort, start, .. } => {
            let with: Vec<String> = [model.clone(), effort.as_ref().map(|e| format!("{e} effort"))].into_iter().flatten().filter(|w| !w.is_empty()).collect();
            let with = if with.is_empty() { String::new() } else { format!(" ({})", with.join(", ")) };
            format!("Creates \"{title}\"{}{with}", if *start { " and starts its agent" } else { "" })
        }
        Does::SendToTask { task_id, .. } => {
            let task = s.board.tasks.get(&(p.host_id.as_str().into(), task_id.as_str().into()));
            format!("Messages {}", task.map_or_else(|| "a task".to_owned(), |t| format!("{}-{} {}", p.key, t.number, t.title)))
        }
        Does::MessageAssistant { .. } | Does::Other => String::new(),
    }
}

pub fn view(s: &State, p: &Project) -> Vec<El> {
    let owner = Owner { host: p.host_id.clone(), profile: p.profile_id.clone(), project: Some(p.id.clone()) };
    let to = owner.clone();
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    let new = ui::button("automations/new", "New automation", Kind::Secondary, look)
        .on_press(move |s: &mut State, tx: &mut Tx| automations::edit(s, to.clone(), None, tx));
    let got = automations::list(s, &owner);
    let list = match &got {
        Got::Asking => Some(ui::spinner(14.0, theme::faint())),
        Got::Refused(_) => None,
        Got::Is(l) if l.automations.is_empty() => Some(faint("No automations yet.")),
        Got::Is(l) => {
            let line = |a: &Automation| {
                let said = Said {
                    owner: &owner,
                    zone: &l.time_zone,
                    detail: detail(s, p, a),
                    aside: None,
                    last: a.last_run.as_ref().and_then(|r| r.detail.clone()).filter(|d| !d.is_empty()),
                    off: "Off",
                    gone: format!("Delete the automation \"{}\"? Its run history goes with it.", a.name),
                };
                automations::line(s, a, said)
            };
            Some(boxed("automations", l.automations.iter().map(line).collect()))
        }
    };
    let why = s.automations.error.as_deref().or(got.refused()).map(|why| ui::error_text(why).key("why"));
    let new = rune::row().key("make").child(new);
    std::iter::once(new).chain(why).chain(list.map(|l| rune::col().key("list").w_full().child(l))).collect()
}
