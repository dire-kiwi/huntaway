//! The morning brief: its routine, its page and items as documents of the assistant's, and the user's ratings.

use super::brief_text::{self, ITEMS_LABEL, LABEL};
use super::text::{BRIEF_FILE, BRIEF_ITEMS_FILE};
use super::{Owner, check_in, here, memory, open, whose_workspace};
use crate::app::{App, Inner};
use crate::automations::{self, model};
use crate::contract::types::*;
use crate::docs::task_documents::{self as documents, Keep};
use crate::error::{Res, invalid, not_found};
use crate::prompts::memory::MEMORY_FILE;
use crate::settings::host as settings;
use crate::tasks::repo;

fn add_routine(app: &App, profile: &str, input: &NewAutomation) -> Res<Automation> {
    here(app, &Owner::profile(profile))?;
    let made = automations::create(app, model::Owner::Profile(profile), input)?;
    app.read(|t| automations::wire(app, t, &made))
}
pub fn add(app: &App, p: &AssistantAddBriefPayload) -> Res<Automation> {
    add_routine(app, &p.profile_id, &brief_text::routine(p.time.as_deref(), p.weekdays.as_deref()))
}
pub fn add_check_in(app: &App, p: &AssistantAddCheckInPayload) -> Res<Automation> {
    let on = app.read(|t| settings::get(t))?.experiments.is_some_and(|all| all.iter().any(|e| e == "check_ins"));
    if !on {
        return Err(invalid("experiment", "check-ins are an experiment: switch them on in Settings → Experiments"));
    }
    add_routine(app, &p.profile_id, &check_in::routine(p.times.as_deref(), p.weekdays.as_deref(), p.google.unwrap_or(false)))
}

/// Keeps the user's rating of an item in the assistant's memory, or takes it back.
pub async fn feedback(app: &App, p: &AssistantBriefFeedbackPayload) -> Res<BriefFeedback> {
    let (_, dir) = open(app, &Owner::profile(&p.profile_id)).await?;
    let kind = brief_text::kind_of(p.kind.as_deref());
    let topic = [&p.topic, &p.text].into_iter().flatten().map(|t| brief_text::clean_topic(t)).find(|t| !t.is_empty());
    let topic = topic.ok_or_else(|| invalid("topic", "say what the item is (its topic or text)"))?;
    let date = memory::today(app);
    let message = match p.rating {
        BriefRating::Clear => format!("Take back a rating of the morning brief ({kind}: {topic})"),
        BriefRating::Up => format!("Rate the morning brief: more {kind}: {topic}"),
        BriefRating::Down => format!("Rate the morning brief: less {kind}: {topic}"),
    };
    let edit = |now: &str| brief_text::apply(now, p.rating, kind, &topic, &date);
    let (content, commit) = memory::change(app, &dir, MEMORY_FILE, &message, edit).await?;
    let line = (p.rating != BriefRating::Clear).then(|| brief_text::line(p.rating, kind, &topic, &date));
    Ok(BriefFeedback { line, content, commit })
}

/// A day's brief, and the items that were written the same day.
pub fn document(app: &Inner, id: &str, asked: Option<i64>) -> Res<TaskDocument> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        if task.kind != TaskKind::Task || task.task_type != Some(TaskType::Assistant) {
            return Err(not_found("brief", id));
        }
        let versions = documents::versions(t, id, LABEL)?;
        let version = asked.or_else(|| versions.last().map(|v| v.version));
        let content = version.map_or(Ok(None), |v| documents::content(t, id, LABEL, v))?;
        if let Some(asked) = asked.filter(|_| content.is_none()) {
            return Err(not_found("version", &asked.to_string()));
        }
        let mut items = vec![];
        if let Some(shown) = versions.iter().find(|v| Some(v.version) == version).map(|v| documents::day_of(app, &v.created_at)) {
            let lists = documents::versions(t, id, ITEMS_LABEL)?;
            if let Some(same) = lists.iter().rfind(|l| documents::day_of(app, &l.created_at) == shown) {
                items = documents::content(t, id, ITEMS_LABEL, same.version)?.map(|text| brief_text::items(&text)).unwrap_or_default();
            }
        }
        Ok(TaskDocument {
            label: TasksDocumentPayloadLabel::Brief,
            file: memory::checked(app, &task).ok().map(|dir| format!("{dir}/{BRIEF_FILE}")),
            version: version.filter(|_| content.is_some()),
            versions,
            content,
            items: Some(items),
        })
    })
}

/// Keeps what an agent in the assistant's workspace wrote of the brief.
pub fn keep(app: &Inner, thread: &Task, end_of_turn: bool) -> Res<()> {
    let Some(owner) = app.read(|t| whose_workspace(t, thread))? else { return Ok(()) };
    let dir = memory::checked(app, &owner)?;
    let mut has_changed = false;
    for (label, file) in [(LABEL, BRIEF_FILE), (ITEMS_LABEL, BRIEF_ITEMS_FILE)] {
        has_changed |= documents::keep_file(app, &owner.id, label, &format!("{dir}/{file}"), Keep { end_of_turn, daily: true })?;
    }
    if !end_of_turn && !has_changed {
        return Ok(());
    }
    app.tx(|t| {
        if end_of_turn {
            documents::close(t, &owner.id, LABEL)?;
            documents::close(t, &owner.id, ITEMS_LABEL)?;
        }
        match repo::get(t, &owner.id)?.filter(|_| has_changed) {
            Some(now) => documents::touched(t, &now),
            None => Ok(()),
        }
    })
}
