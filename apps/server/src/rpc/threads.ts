import { Effect, Layer, Stream } from "effect"
import { AssistantRpcs, AutomationRpcs, Conflict, Invalid, NotFound, PermissionRpcs, Session, ThreadRpcs, WorkflowRpcs } from "@huntaway/contracts"
import type { AnsweredBy, ProfileId, ProjectId } from "@huntaway/contracts"
import { Assistant, ownerOf as assistantOwner } from "../assistant/Assistant.ts"
import { Brief } from "../assistant/Brief.ts"
import { Connections } from "../assistant/Connections.ts"
import { Google } from "../assistant/Google.ts"
import { Suggestions } from "../assistant/Suggestions.ts"
import { Tracked } from "../assistant/Tracked.ts"
import { Automations } from "../automations/Automations.ts"
import type { Owner } from "../automations/Automations.ts"
import { AssistantHost } from "../hosts/AssistantHost.ts"
import { Permissions } from "../permissions/Permissions.ts"
import { Questions } from "../permissions/Questions.ts"
import { Push } from "../push/Push.ts"
import { Threads } from "../threads/Threads.ts"
import { WorkflowEngine } from "../workflows/WorkflowEngine.ts"
import type { WorkflowRefused } from "../workflows/WorkflowEngine.ts"
import { Workflows } from "../workflows/Workflows.ts"
import { actor, notFound, profileNotFound, projectNotFound, sendRefused, taskNotFound } from "./errors.ts"

const taskNotFoundErr = (e: { readonly id: string }) => new NotFound({ what: "task", id: e.id })

export const ThreadHandlers = ThreadRpcs.toLayer(
  Effect.gen(function* () {
    const threads = yield* Threads
    const questions = yield* Questions
    const connections = yield* Connections
    const suggestions = yield* Suggestions
    const push = yield* Push
    const cardErrors = {
      TaskNotFound: taskNotFound,
      QuestionNotFound: (e: { readonly request_id: string }) => Effect.fail(new NotFound({ what: "connection card", id: e.request_id })),
      QuestionClosed: (e: { readonly reason: "answered" | "moved_on"; readonly detail: string }) =>
        Effect.fail(new Conflict({ reason: e.reason === "answered" ? "not_pending" : "moved_on", detail: e.detail })),
      SendRefused: sendRefused,
    }
    return ThreadRpcs.of({
      "threads.watch": ({ task_id, limit, since }) => threads.watch(task_id, { limit, since }).pipe(Stream.mapError(taskNotFoundErr)),
      "threads.page": ({ task_id, before, limit }) => threads.page(task_id, before, limit).pipe(Effect.mapError(taskNotFoundErr)),
      "threads.answerQuestion": ({ task_id, request_id, choices, text }) =>
        questions.answer(task_id, request_id, { choices, text }).pipe(
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            QuestionNotFound: (e) => Effect.fail(new NotFound({ what: "question", id: e.request_id })),
            QuestionClosed: (e) => Effect.fail(new Conflict({ reason: e.reason === "answered" ? "not_pending" : "moved_on", detail: e.detail })),
            AnswerInvalid: (e) => Effect.fail(new Invalid({ field: "answer", reason: e.reason })),
            ApprovalRefused: (e) => Effect.fail(new Conflict({ reason: e.reason, detail: e.detail })),
            SendRefused: sendRefused,
          }),
        ),
      "threads.checkConnection": ({ task_id, request_id }) => connections.check(task_id, request_id).pipe(Effect.catchTags(cardErrors)),
      "threads.skipConnection": ({ task_id, request_id }) => connections.skip(task_id, request_id).pipe(Effect.catchTags(cardErrors)),
      "threads.actOnSuggestion": ({ task_id, item_id, index, choice, todos_override }) =>
        Effect.flatMap(actor, (by) => suggestions.act(task_id, item_id, index, choice, { by, beforeMove: push.noteMove, todosOverride: todos_override })).pipe(
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            SuggestionNotFound: (e) => Effect.fail(new NotFound({ what: "suggestion", id: `${e.item_id}#${e.index}` })),
            SuggestionClosed: (e) => Effect.fail(new Conflict({ reason: "not_pending", detail: e.detail })),
            SendRefused: sendRefused,
          }),
        ),
    })
  }),
)

const answeredBy: Effect.Effect<AnsweredBy, never, Session> = Effect.map(Session, (s) => (s.kind === "device" ? "push" : "user"))
const automationNotFound = notFound("automation")
const automationOwner = (p: { readonly project_id?: ProjectId | undefined; readonly profile_id?: ProfileId | undefined }): Effect.Effect<Owner, Invalid> =>
  p.project_id !== undefined
    ? Effect.succeed({ _tag: "Project", id: p.project_id })
    : p.profile_id !== undefined
      ? Effect.succeed({ _tag: "Profile", id: p.profile_id })
      : Effect.fail(new Invalid({ field: "project_id", reason: "give project_id (a project's automations) or profile_id (a profile's routines)" }))
const workflowRefused = (e: WorkflowRefused) =>
  Effect.fail(e.invalid ? new Invalid({ field: "task_id", reason: e.reason }) : new Conflict({ reason: "changed_meanwhile", detail: e.reason }))

const ThreadExtras = PermissionRpcs.merge(AssistantRpcs, AutomationRpcs, WorkflowRpcs)
export const AllThreadHandlers = Layer.merge(
  ThreadHandlers,
  ThreadExtras.toLayer(
    Effect.gen(function* () {
      const permissions = yield* Permissions
      const assistant = yield* Assistant
      const brief = yield* Brief
      const google = yield* Google
      const tracked = yield* Tracked
      const assistantHost = yield* AssistantHost
      const automations = yield* Automations
      const workflows = yield* Workflows
      const engine = yield* WorkflowEngine
      const sent = { TaskNotFound: taskNotFound, SendRefused: sendRefused }
      const owners = { ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound }
      return ThreadExtras.of({
        "permissions.pending": ({ task_id, profile_id }) => permissions.pending({ task: task_id, profile: profile_id }),
        "permissions.answer": ({ id, answer }) =>
          Effect.flatMap(answeredBy, (by) => permissions.answer(id, answer, by)).pipe(
            Effect.map((status) => ({ status })),
            Effect.catchTags({
              PromptNotFound: notFound("permission request"),
              PromptNotPending: () => Effect.fail(new Conflict({ reason: "not_pending", detail: "this request is no longer pending" })),
              PromptMovedOn: () =>
                Effect.fail(new Conflict({ reason: "moved_on", detail: "the conversation has moved on since this was asked: reply in the thread instead" })),
              TaskNotFound: taskNotFound,
              SendRefused: sendRefused,
            }),
          ),
        "permissions.approvals": () => permissions.approvals,
        "assistant.get": ({ profile_id, project_id, here }) => assistantHost.get(assistantOwner(profile_id, project_id), here ?? false),
        "assistant.send": ({ profile_id, project_id, text, here }) =>
          assistantHost.send(assistantOwner(profile_id, project_id), text, here ?? false).pipe(Effect.catchTags(sent)),
        "assistant.memory": ({ profile_id, project_id }) => assistant.memory(assistantOwner(profile_id, project_id)),
        "assistant.memoryFile": ({ profile_id, project_id, path, rev }) => assistant.memoryFile(assistantOwner(profile_id, project_id), path, rev ?? null),
        "assistant.writeMemoryFile": ({ profile_id, project_id, path, content, expected, force }) =>
          assistant.writeMemoryFile(assistantOwner(profile_id, project_id), path, content, expected ?? null, force ?? false),
        "assistant.memoryHistory": ({ profile_id, project_id, path }) => assistant.memoryHistory(assistantOwner(profile_id, project_id), path ?? null),
        "assistant.memoryDiff": ({ profile_id, project_id, rev, path }) => assistant.memoryDiff(assistantOwner(profile_id, project_id), rev, path ?? null),
        "assistant.restoreMemory": ({ profile_id, project_id, path, rev }) => assistant.restoreMemory(assistantOwner(profile_id, project_id), path, rev),
        "assistant.importMemory": ({ profile_id, project_id, text }) =>
          assistant.importMemory(assistantOwner(profile_id, project_id), text).pipe(Effect.catchTags(sent)),
        "assistant.google": ({ profile_id, check }) => google.status(profile_id, check ?? false),
        "assistant.setupGoogle": ({ profile_id }) => google.setup(profile_id),
        "assistant.addBrief": ({ profile_id, time, weekdays }) => brief.add(profile_id, time ?? null, weekdays ?? null),
        "assistant.addCheckIn": (p) => brief.addCheckIn(p.profile_id, p.times ?? null, p.weekdays ?? null, p.google ?? false),
        "assistant.briefFeedback": ({ profile_id, rating, kind, topic, text }) =>
          brief.feedback(profile_id, rating, { kind: kind ?? null, topic: topic ?? null, text: text ?? null }),
        "tasks.removeTracked": ({ id, ids }) => tracked.remove(id, ids).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
        "automations.list": (p) => Effect.flatMap(automationOwner(p), automations.list).pipe(Effect.catchTags(owners)),
        "automations.get": ({ id }) => automations.get(id).pipe(Effect.catchTag("AutomationNotFound", automationNotFound)),
        "automations.create": (p) =>
          Effect.flatMap(automationOwner(p), (owner) => automations.create(owner, p.automation)).pipe(
            Effect.flatMap(automations.wire),
            Effect.catchTags(owners),
          ),
        "automations.update": ({ id, patch }) =>
          automations
            .update(id, patch)
            .pipe(Effect.flatMap(automations.wire), Effect.catchTags({ AutomationNotFound: automationNotFound, ProjectNotFound: projectNotFound })),
        "automations.delete": ({ id }) => automations.delete(id).pipe(Effect.asVoid, Effect.catchTag("AutomationNotFound", automationNotFound)),
        "automations.run": ({ id, payload, event }) =>
          automations.runNow(id, { payload, event }).pipe(Effect.catchTag("AutomationNotFound", automationNotFound)),
        "automations.runs": ({ id }) => automations.runs(id).pipe(Effect.catchTag("AutomationNotFound", automationNotFound)),
        "workflows.list": ({ project_id }) => workflows.list(project_id),
        "workflows.get": ({ id }) => workflows.get(id),
        "workflows.create": ({ workflow }) => workflows.create(workflow),
        "workflows.update": ({ id, patch }) => workflows.update(id, patch),
        "workflows.delete": ({ id }) => workflows.delete(id).pipe(Effect.asVoid),
        "workflows.run": ({ id, task_id }) => engine.run(id, task_id).pipe(Effect.catchTag("WorkflowRefused", workflowRefused)),
        "workflows.runsOfTask": ({ task_id }) => engine.runsOfTask(task_id),
        "workflows.stopRun": ({ id }) => engine.stopRun(id, "Stopped by the user.").pipe(Effect.map((stopped) => ({ stopped }))),
      })
    }),
  ),
)
