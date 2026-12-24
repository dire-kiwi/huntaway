//! What the methods about threads and their agents do.

use serde_json::{Value, json};

use super::{Answer, Session, arg, one};
use crate::agents::{approvals, context, prompt, stack_titles, tools};
use crate::app::App;
use crate::assistant::{self, Owner, brief, connections, google, memory, suggestions, tracked};
use crate::automations;
use crate::contract::types::*;
use crate::docs::task_documents;
use crate::error::{Res, invalid};
use crate::images;
use crate::learning::{self, guide};
use crate::permissions::{self, questions};
use crate::profiles::usage;
use crate::push;
use crate::runs;
use crate::servers;
use crate::tasks::{self, attachments, repo, stack_threads};
use crate::terminal;
use crate::workflows::{self, engine};

/// The assistant that a payload is about, with its folder.
async fn workspace(app: &App, payload: &Value) -> Res<(Task, String)> {
    let profile = payload["profile_id"].as_str().unwrap_or_default();
    assistant::open(app, &Owner::new(profile, payload["project_id"].as_str())).await
}

/// The methods here, or those of git and GitHub.
#[allow(clippy::too_many_lines, clippy::wildcard_imports)] // A table of the methods, each with its own payload.
pub async fn call(app: &App, session: &Session, name: &str, payload: Value) -> Res<Answer> {
    let nothing = || one(&Value::Null);
    let word = |key: &str| payload[key].as_str().unwrap_or_default().to_owned();
    let id = word("id");
    match name {
        "host.usage" => one(&usage::list(app, payload["refresh"].as_bool().unwrap_or(false)).await?),

        "tasks.stopServer" => one(&servers::stop(app, &id, payload["port"].as_i64().unwrap_or_default()).await?),
        "tasks.forwardServer" => one(&servers::forward::forward(app, &id, payload["port"].as_i64().unwrap_or_default()).await?),
        "terminal.status" => one(&terminal::status(app, &word("task_id"), payload["tool"].as_str()).await?),
        "terminal.open" => one(&json!({"ticket": terminal::open(app, &word("task_id"), payload["tool"].as_str())?})),
        "terminal.kill" => {
            terminal::kill(app, &word("task_id"), payload["tool"].as_str()).await?;
            nothing()
        }
        "terminal.keepalive" => {
            terminal::keepalive(app, &word("task_id"), &word("tool"))?;
            nothing()
        }

        "hub.push.info" => one(&push::info(app)?),
        "hub.push.subscribe" => one(&push::subscribe(app, &arg(payload)?)?),
        "hub.push.update" => one(&push::update(app, &arg(payload)?)?),
        "hub.push.unsubscribe" => {
            push::unsubscribe(app, &id)?;
            nothing()
        }
        "hub.push.test" => {
            push::test(app, &id).await?;
            nothing()
        }

        "attachments.upload" => {
            let p: AttachmentsUploadPayload = arg(payload)?;
            one(&attachments::upload(app, &p.name, &p.data)?)
        }
        "attachments.get" => one(&attachments::get(app, &id, &word("name"))?),
        "images.list" => one(&app.read(|t| images::list(t, &word("project_id")))?),
        "images.ofTask" => one(&app.read(|t| images::of_task(t, &word("task_id")))?),
        "images.attach" => one(&images::attach(app, &id, payload["attached"] == true)?),
        "images.remove" => {
            images::remove(app, &id)?;
            nothing()
        }

        "learning.subjects" => match (payload["project_id"].as_str(), payload["profile_id"].as_str()) {
            (Some(id), None) => one(&learning::list(app, &learning::Of::Project(id))?),
            (None, Some(id)) => one(&learning::list(app, &learning::Of::Profile(id))?),
            _ => Err(invalid("project_id", "give a project or a profile, not both")),
        },
        "learning.subject" => one(&learning::get(app, &id)?),
        "learning.create" => one(&learning::create(app, &arg::<LearningCreatePayload>(payload)?.subject).await?),
        "learning.update" => one(&learning::update(app, &id, &arg::<LearningUpdatePayload>(payload)?.patch).await?),
        "learning.remove" => {
            learning::remove(app, &id, session.actor()).await?;
            nothing()
        }
        "learning.guide" => one(&guide::get(app, &id)?),
        "learning.ask" => one(&guide::ask(app, &id, &arg::<LearningAskPayload>(payload)?.question).await?),
        "learning.reply" => one(&guide::reply(app, &id, &word("text")).await?),
        "learning.resolve" => one(&guide::resolve(app, &id, payload["resolved"] == true)?),
        "learning.removeComment" => {
            guide::remove_comment(app, &id)?;
            nothing()
        }
        "learning.file" => one(&guide::file(app, &id, &arg::<LearningFilePayload>(payload)?.file)?),
        "learning.saveFile" => {
            let p: LearningSaveFilePayload = arg(payload)?;
            one(&guide::save_file(app, &id, &p.file, &p.content)?)
        }
        "learning.resetFile" => one(&guide::reset_file(app, &id, &arg::<LearningFilePayload>(payload)?.file)?),
        "learning.languageServer" => one(&guide::language_server(app, &id, &word("language"))?),

        "assistant.get" => {
            let p: AssistantGetPayload = arg(payload)?;
            one(&assistant::wire(app, &assistant::get(app, &Owner::new(&p.profile_id, p.project_id.as_deref()), p.here.unwrap_or(false)).await?)?)
        }
        "assistant.send" => {
            let p: AssistantSendPayload = arg(payload)?;
            let owner = Owner::new(&p.profile_id, p.project_id.as_deref());
            one(&assistant::wire(app, &assistant::send(app, &owner, &p.text, p.here.unwrap_or(false)).await?)?)
        }
        "assistant.importMemory" => {
            let p: AssistantImportMemoryPayload = arg(payload)?;
            one(&assistant::import_memory(app, &Owner::new(&p.profile_id, p.project_id.as_deref()), &p.text).await?)
        }
        "assistant.memory" => {
            let (task, dir) = workspace(app, &payload).await?;
            one(&memory::overview(app, &task.id, &dir))
        }
        "assistant.memoryFile" => {
            let p: AssistantMemoryFilePayload = arg(payload.clone())?;
            one(&memory::read(&workspace(app, &payload).await?.1, &p.path, p.rev.as_deref()).await?)
        }
        "assistant.writeMemoryFile" => {
            let p: AssistantWriteMemoryFilePayload = arg(payload.clone())?;
            let dir = workspace(app, &payload).await?.1;
            one(&memory::write(app, &dir, &p.path, &p.content, p.expected.as_deref(), p.force.unwrap_or(false)).await?)
        }
        "assistant.memoryHistory" => one(&memory::history(&workspace(app, &payload).await?.1, payload["path"].as_str()).await?),
        "assistant.memoryDiff" => one(&memory::diff(&workspace(app, &payload).await?.1, &word("rev"), payload["path"].as_str()).await?),
        "assistant.restoreMemory" => one(&memory::restore(app, &workspace(app, &payload).await?.1, &word("path"), &word("rev")).await?),
        "assistant.google" => one(&google::status(app, &word("profile_id"), payload["check"].as_bool().unwrap_or(false)).await?),
        "assistant.setupGoogle" => one(&google::setup(app, &word("profile_id"))?),
        "assistant.addBrief" => one(&brief::add(app, &arg(payload)?)?),
        "assistant.addCheckIn" => one(&brief::add_check_in(app, &arg(payload)?)?),
        "assistant.briefFeedback" => one(&brief::feedback(app, &arg(payload)?).await?),
        "threads.checkConnection" => one(&connections::check(app, &word("task_id"), &word("request_id")).await?),
        "threads.skipConnection" => one(&connections::skip(app, &word("task_id"), &word("request_id")).await?),
        "tasks.document" => {
            let p: TasksDocumentPayload = arg(payload)?;
            one(&match p.label {
                Some(TasksDocumentPayloadLabel::Brief) => brief::document(app, &p.id, p.version)?,
                label => task_documents::get(app, &p.id, label.and_then(|l| DocumentLabel::read(l.as_str())), p.version)?,
            })
        }

        "agentTools.get" => one(&tools::global(app)?),
        "agentTools.project" => one(&tools::project(app, &word("project_id"))?),
        "agentTools.updateProject" => {
            let p: AgentToolsUpdateProjectPayload = arg(payload)?;
            one(&tools::update_project(app, &p.project_id, &p.patch)?)
        }
        "agentTools.setSwitch" => {
            tools::set_switch(app, &arg(payload)?)?;
            nothing()
        }
        "agentTools.addSkill" => {
            let p: AgentToolsAddSkillPayload = arg(payload)?;
            one(&tools::add_skill(app, p.project_id.as_deref(), &p.skill)?)
        }
        "agentTools.updateSkill" => {
            let p: AgentToolsUpdateSkillPayload = arg(payload)?;
            one(&tools::update_skill(app, p.project_id.as_deref(), &p.id, &p.skill)?)
        }
        "agentTools.removeSkill" => {
            tools::remove_skill(app, payload["project_id"].as_str(), &id)?;
            nothing()
        }
        "agentTools.addServer" => {
            let p: AgentToolsAddServerPayload = arg(payload)?;
            one(&tools::add_server(app, p.project_id.as_deref(), &p.server)?)
        }
        "agentTools.updateServer" => {
            let p: AgentToolsUpdateServerPayload = arg(payload)?;
            one(&tools::update_server(app, p.project_id.as_deref(), &p.id, &p.server)?)
        }
        "agentTools.removeServer" => {
            tools::remove_server(app, payload["project_id"].as_str(), &id)?;
            nothing()
        }
        "agentTools.addSource" => {
            let p: AgentToolsAddSourcePayload = arg(payload)?;
            one(&tools::add_source(app, &p.url, p.r#ref.as_deref(), p.subdir.as_deref()).await?)
        }
        "agentTools.updateSource" => one(&tools::update_source(app, &id).await?),
        "agentTools.removeSource" => {
            tools::remove_source(app, &id).await?;
            nothing()
        }

        "approvalRules.get" => one(&approvals::get(app, &word("profile_id"))?),
        "approvalRules.set" => {
            let p: ApprovalRulesSetPayload = arg(payload)?;
            one(&approvals::set(app, &p.profile_id, &p.update)?)
        }
        "approvalRules.log" => one(&approvals::log(app, &word("profile_id"), payload["limit"].as_i64())?),

        "permissions.pending" => one(&permissions::pending(app, payload["task_id"].as_str(), payload["profile_id"].as_str())?),
        "permissions.approvals" => one(&app.read(|t| permissions::approvals(t))?),
        "permissions.answer" => {
            let p: PermissionsAnswerPayload = arg(payload)?;
            let by = if session.device_id.is_some() { AnsweredBy::Push } else { AnsweredBy::User };
            one(&json!({"status": permissions::answer(app, &p.id, &p.answer, by).await?}))
        }

        "projects.systemPrompt" => {
            let p: ProjectsSystemPromptPayload = arg(payload)?;
            one(&prompt::preview(app, &p.id, &p.options).await?)
        }
        "projects.setupThread" => one(&runs::setup::start(app, &id, payload["message"].as_str().unwrap_or_default()).await?),

        "threads.actOnSuggestion" => {
            let p: ThreadsActOnSuggestionPayload = arg(payload)?;
            let index = usize::try_from(p.index).unwrap_or(usize::MAX);
            suggestions::act(app, &p.task_id, &p.item_id, index, p.choice, session.actor(), p.todos_override == Some(true)).await?;
            nothing()
        }
        "tasks.removeTracked" => {
            let p: TasksRemoveTrackedPayload = arg(payload)?;
            one(&tracked::remove(app, &p.id, &p.ids).await?)
        }
        "threads.answerQuestion" => {
            let p: ThreadsAnswerQuestionPayload = arg(payload)?;
            let (choices, text) = (p.choices.unwrap_or_default(), p.text.flatten());
            one(&questions::answer(app, &p.task_id, &p.request_id, &choices, text.as_deref()).await?)
        }

        "tasks.create" => {
            let p: TasksCreatePayload = arg(payload)?;
            let task = tasks::create(app, &p.task, &session.actor()).await?;
            one(&runs::created(app, task, &p.task).await?)
        }
        "tasks.delete" => {
            runs::deletion::delete(app, &id, payload["delete_branch"].as_bool().unwrap_or(false), session.actor()).await?;
            nothing()
        }
        "tasks.send" => one(&questions::send(app, &id, &word("text"), payload["queue"].as_bool().unwrap_or(false)).await?),
        "tasks.stop" => {
            app.read(|t| repo::need(t, &id))?;
            one(&json!({"stopped": engine::stop_task(app, &id).await?}))
        }
        "tasks.dropQueued" => one(&runs::drop_queued(app, &id).await?),
        "tasks.stopBackground" => {
            app.read(|t| repo::need(t, &id))?;
            one(&json!({"stopping": runs::stop_background(app, &id, payload["background_id"].as_str())?}))
        }
        "tasks.waitForLimit" => one(&runs::wait_for_reset(app, &id).await?),
        "tasks.context" => one(&context::view(app, &id)?),
        "tasks.skills" => one(&tools::of_task(app, &id).await?),
        "tasks.updateStack" => {
            let p: TasksUpdateStackPayload = arg(payload)?;
            one(&stack_titles::update(app, &p.id, p.title.as_deref(), p.description.as_deref(), p.regenerate.unwrap_or(false)).await?)
        }
        "tasks.stackThread" => one(&stack_threads::thread(app, &id)?),
        "automations.list" => {
            let p: AutomationsListPayload = arg(payload)?;
            one(&automations::list(app, automations::owner(p.project_id.as_ref(), p.profile_id.as_ref())?)?)
        }
        "automations.get" => one(&automations::get(app, &id)?),
        "automations.create" => {
            let p: AutomationsCreatePayload = arg(payload)?;
            let made = automations::create(app, automations::owner(p.project_id.as_ref(), p.profile_id.as_ref())?, &p.automation)?;
            one(&automations::get(app, &made.id)?)
        }
        "automations.update" => one(&automations::get(app, &automations::update(app, &id, &arg::<AutomationsUpdatePayload>(payload)?.patch)?.id)?),
        "automations.delete" => {
            automations::delete(app, &id)?;
            nothing()
        }
        "automations.run" => {
            let p: AutomationsRunPayload = arg(payload)?;
            one(&automations::run_now(app, &p.id, p.payload, p.event.as_deref()).await?)
        }
        "automations.runs" => one(&automations::runs(app, &id)?),

        "workflows.list" => one(&workflows::list(app, &word("project_id"))?),
        "workflows.get" => one(&workflows::get(app, &id)?),
        "workflows.create" => {
            let NewWorkflow { project_id, name, graph, enabled, .. } = arg::<WorkflowsCreatePayload>(payload)?.workflow;
            one(&workflows::create(app, &project_id, &name, &graph, enabled.unwrap_or(true))?)
        }
        "workflows.update" => one(&workflows::update(app, &id, &arg::<WorkflowsUpdatePayload>(payload)?.patch).await?),
        "workflows.delete" => {
            workflows::delete(app, &id).await?;
            nothing()
        }
        "workflows.run" => one(&engine::run(app, &id, &word("task_id")).await?),
        "workflows.runsOfTask" => one(&engine::runs_of_task(app, &word("task_id"))?),
        "workflows.stopRun" => one(&json!({"stopped": engine::stop_run(app, &id).await?})),

        _ => Box::pin(super::git::call(app, session, name, payload)).await,
    }
}
