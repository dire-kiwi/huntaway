import { Effect } from "effect"
import {
  AttachmentRpcs,
  CheckpointRpcs,
  Conflict,
  FanoutRpcs,
  GitRpcs,
  ImageRpcs,
  Invalid,
  NotFound,
  TaskDocumentRpcs,
  TaskRpcs,
  Unavailable,
} from "@huntaway/contracts"
import type { Task, TaskId } from "@huntaway/contracts"
import { AgentTools } from "../agents/AgentTools.ts"
import { ContextMeter } from "../agents/ContextMeter.ts"
import { StackTitles } from "../agents/StackTitles.ts"
import { Brief } from "../assistant/Brief.ts"
import { TaskDocuments } from "../docs/TaskDocuments.ts"
import { ChangesTab } from "../git/ChangesTab.ts"
import type { ChangesError } from "../git/ChangesTab.ts"
import { Checkpoints } from "../git/Checkpoints.ts"
import { FilesTab } from "../git/FilesTab.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { Worktrees } from "../git/Worktrees.ts"
import { PullRequests } from "../github/PullRequests.ts"
import { Images } from "../images/Images.ts"
import { MergeTargets } from "../merge/MergeTargets.ts"
import { UserMessages } from "../permissions/UserMessages.ts"
import { Push } from "../push/Push.ts"
import { Fanout } from "../review/Fanout.ts"
import type { FanoutRefused } from "../review/Fanout.ts"
import { InReview } from "../review/InReview.ts"
import type { FixChecksRefused } from "../review/InReview.ts"
import type { ReviewRefused } from "../review/model.ts"
import { Reviews } from "../review/Reviews.ts"
import { Summaries } from "../review/Summaries.ts"
import { DevServers } from "../runs/DevServers.ts"
import { PortForwards } from "../runs/PortForwards.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { StackThreads } from "../tasks/StackThreads.ts"
import { TaskRefs } from "../tasks/TaskRefs.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { WorkflowEngine } from "../workflows/WorkflowEngine.ts"
import { actor, notFound, profileNotFound, projectNotFound, sendRefused, taskNotFound } from "./errors.ts"

export { actor, sendRefused } from "./errors.ts"

const reviewRefused = (e: ReviewRefused) =>
  Effect.fail(e.invalid ? new Invalid({ field: "id", reason: e.reason }) : new Conflict({ reason: "changed_meanwhile", detail: e.reason }))
const fixRefused = (e: FixChecksRefused) =>
  Effect.fail(
    e.reason === "not_open"
      ? new Conflict({ reason: "pr_not_open", detail: e.detail })
      : e.reason === "nothing_failed"
        ? new Conflict({ reason: "nothing_failed", detail: e.detail })
        : new Invalid({ field: "pr_url", reason: e.detail }),
  )
const fanoutRefused = (e: FanoutRefused) => Effect.fail(new Invalid({ field: "fanout_id", reason: e.reason }))
const imageNotFound = notFound("image")
const busy = (e: { readonly message: string }) => Effect.fail(new Conflict({ reason: "agent_running", detail: e.message }))
const gitUnavailable = (e: { readonly reason: string }) => Effect.fail(new Unavailable({ what: "git", reason: e.reason }))
const conflictOf = (e: { readonly reason: Conflict["reason"]; readonly detail: string }) => Effect.fail(new Conflict({ reason: e.reason, detail: e.detail }))
const invalidOf = (e: { readonly field: string; readonly reason: string }) => Effect.fail(new Invalid({ field: e.field, reason: e.reason }))
const changes = <A>(effect: Effect.Effect<A, ChangesError>) =>
  effect.pipe(Effect.catchTags({ TaskNotFound: taskNotFound, ChangesRefused: conflictOf, ChangesInvalid: invalidOf, GitFailed: gitUnavailable }))

const TaskAllRpcs = TaskRpcs.merge(AttachmentRpcs, TaskDocumentRpcs, FanoutRpcs, ImageRpcs, GitRpcs, CheckpointRpcs)

export const AllTaskHandlers = TaskAllRpcs.toLayer(
  Effect.gen(function* () {
    const tasks = yield* Tasks
    const push = yield* Push
    const refs = yield* TaskRefs
    const runs = yield* Runs
    const deletion = yield* TaskDeletion
    const userMessages = yield* UserMessages
    const devServers = yield* DevServers
    const portForwards = yield* PortForwards
    const meter = yield* ContextMeter
    const stackTitles = yield* StackTitles
    const stackThreads = yield* StackThreads
    const targets = yield* MergeTargets
    const reviews = yield* Reviews
    const workflowEngine = yield* WorkflowEngine
    const summaries = yield* Summaries
    const inReview = yield* InReview
    const pullRequests = yield* PullRequests
    const agentTools = yield* AgentTools
    const attachments = yield* Attachments
    const documents = yield* TaskDocuments
    const brief = yield* Brief
    const fanout = yield* Fanout
    const images = yield* Images
    const worktrees = yield* Worktrees
    const base = yield* TaskBase
    const tab = yield* ChangesTab
    const code = yield* FilesTab
    const checkpoints = yield* Checkpoints
    const orTask = (id: TaskId) => (t: Task | null) => (t !== null ? Effect.succeed(t) : tasks.get(id))
    const reviewErrors = { TaskNotFound: taskNotFound, SendRefused: sendRefused, ReviewRefused: reviewRefused }
    const fanoutErrs = { TaskNotFound: taskNotFound, FanoutRefused: fanoutRefused }
    return TaskAllRpcs.of({
      "tasks.list": ({ filter }) => tasks.list(filter).pipe(Effect.catchTag("ProjectNotFound", projectNotFound)),
      "tasks.get": ({ id }) =>
        refs
          .resolve(id)
          .pipe(Effect.catchTags({ TaskNotFound: taskNotFound, TaskRefAmbiguous: (e) => Effect.fail(new NotFound({ what: "task", id: e.ref })) })),
      "tasks.create": ({ task }) =>
        Effect.flatMap(actor, (by) => tasks.create(task, by)).pipe(
          Effect.flatMap((created) => runs.created(created, task)),
          Effect.catchTags({ ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound }),
          Effect.catchTags({ TaskNotFound: taskNotFound, SendRefused: sendRefused }),
        ),
      "tasks.update": ({ id, patch }) =>
        Effect.flatMap(actor, (by) =>
          Effect.andThen(patch.status === undefined ? Effect.void : push.noteMove(id, patch.status), tasks.update(id, patch, by)),
        ).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.delete": ({ id, delete_branch }) =>
        Effect.flatMap(actor, (by) => deletion.delete(id, { deleteBranch: delete_branch ?? false }, by)).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.send": ({ id, text, queue }) =>
        userMessages.send(id, text, queue).pipe(Effect.catchTags({ TaskNotFound: taskNotFound, SendRefused: sendRefused })),
      "tasks.stop": ({ id }) => tasks.get(id).pipe(Effect.andThen(workflowEngine.stopTask(id)), Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.review": ({ id }) => reviews.start(id, true).pipe(Effect.flatMap(orTask(id)), Effect.catchTags(reviewErrors)),
      "tasks.extendReview": ({ id }) => reviews.extend(id).pipe(Effect.catchTags(reviewErrors)),
      "tasks.summarize": ({ id }) => summaries.start(id, true).pipe(Effect.flatMap(orTask(id)), Effect.catchTags(reviewErrors)),
      "tasks.dropQueued": ({ id }) => runs.dropQueued(id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.stopServer": ({ id, port }) => devServers.stop(id, port).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.forwardServer": ({ id, port }) => portForwards.forward(id, port).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.stopBackground": ({ id, background_id }) =>
        tasks.get(id).pipe(
          Effect.andThen(runs.stopBackground(id, background_id ?? null)),
          Effect.map((stopping) => ({ stopping })),
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            BackgroundRefused: (e) => Effect.fail(new Conflict({ reason: "changed_meanwhile", detail: e.reason })),
          }),
        ),
      "tasks.waitForLimit": ({ id }) =>
        runs.waitForReset(id).pipe(
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            WaitRefused: (e) =>
              Effect.fail(e.invalid ? new Invalid({ field: "id", reason: e.reason }) : new Conflict({ reason: "changed_meanwhile", detail: e.reason })),
          }),
        ),
      "tasks.context": ({ id }) => meter.get(id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.updateStack": ({ id, title, description, regenerate }) =>
        stackTitles
          .update(id, { title, description, regenerate })
          .pipe(Effect.catchTags({ TaskNotFound: taskNotFound, StackInvalid: (e) => Effect.fail(new Invalid({ field: e.field, reason: e.reason })) })),
      "tasks.stackThread": ({ id }) => stackThreads.thread(id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.mergeTarget": ({ id, to }) => targets.setTarget(id, to).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.mergeStack": ({ id }) => targets.mergeStack(id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "tasks.fixChecks": ({ id }) =>
        inReview.fixChecks(id).pipe(Effect.catchTags({ TaskNotFound: taskNotFound, SendRefused: sendRefused, FixChecksRefused: fixRefused })),
      "tasks.unmerged": ({ id }) =>
        tasks.get(id).pipe(
          Effect.flatMap((t) => pullRequests.unmerged(t)),
          Effect.map((unmerged) => ({ unmerged })),
          Effect.catchTag("TaskNotFound", taskNotFound),
        ),
      "tasks.skills": ({ id }) => agentTools.taskSkills(id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "attachments.upload": ({ name, data }) => attachments.upload(name, data),
      "attachments.get": ({ id, name }) =>
        attachments
          .get(id, name)
          .pipe(Effect.catchTag("AttachmentNotFound", (e) => Effect.fail(new NotFound({ what: "attachment", id: `${e.id}/${e.file}` })))),
      "tasks.document": ({ id, label, version }) =>
        label === "brief"
          ? brief.document(id, version).pipe(Effect.catchTag("TaskNotFound", taskNotFound))
          : documents
              .get(id, label, version)
              .pipe(
                Effect.catchTags({ TaskNotFound: taskNotFound, VersionNotFound: (e) => Effect.fail(new NotFound({ what: "version", id: String(e.version) })) }),
              ),
      "tasks.fanout": ({ id }) => fanout.facts(id).pipe(Effect.catchTags(fanoutErrs)),
      "tasks.pickFanout": ({ id, pick }) => fanout.pick(id, pick).pipe(Effect.catchTags(fanoutErrs)),
      "images.list": ({ project_id }) => images.list(project_id),
      "images.ofTask": ({ task_id }) => images.ofTask(task_id),
      "images.attach": ({ id, attached }) => images.attach(id, attached).pipe(Effect.catchTag("ImageNotFound", imageNotFound)),
      "images.remove": ({ id }) => images.remove(id).pipe(Effect.catchTag("ImageNotFound", imageNotFound)),
      "git.setupWorktree": ({ id }) =>
        worktrees.setup(id, { idle: true }).pipe(
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            AgentInWorktree: busy,
            WorktreeFailed: (e) => Effect.fail(new Invalid({ field: "worktree", reason: e.reason })),
          }),
        ),
      "git.teardownWorktree": ({ id, force, delete_branch }) =>
        worktrees.teardown(id, { idle: true, force: force ?? false, deleteBranch: delete_branch ?? false }).pipe(
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            AgentInWorktree: busy,
            WorktreeFailed: (e) => Effect.fail(new Conflict({ reason: "worktree_kept", detail: e.reason })),
          }),
        ),
      "git.taskDiff": ({ id }) => base.diff(id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "git.mergeWork": ({ id }) => tasks.get(id).pipe(Effect.flatMap(base.mergeWork), Effect.catchTag("TaskNotFound", taskNotFound)),
      "git.status": ({ id }) => changes(tab.status(id)),
      "git.diff": ({ id, path, staged, untracked }) => changes(tab.diff(id, path, { staged: staged ?? false, untracked: untracked ?? false })),
      "git.show": ({ id, rev, stash }) => changes(tab.show(id, rev, stash ?? false)),
      "git.files": ({ id, ignored, open }) => changes(code.files(id, { ignored: ignored ?? false, open: open ?? [] })),
      "git.readFile": ({ id, path }) => changes(code.read(id, path)),
      "git.symbol": ({ id, name, path }) => changes(code.symbol(id, name, path)),
      "git.stage": ({ id, paths }) => changes(tab.stage(id, paths)),
      "git.unstage": ({ id, paths }) => changes(tab.unstage(id, paths)),
      "git.discard": ({ id, paths, staged }) => changes(tab.discard(id, paths, staged ?? false)),
      "git.apply": ({ id, patch, cached, reverse }) => changes(tab.apply(id, patch, { cached: cached ?? false, reverse: reverse ?? false })),
      "git.commit": ({ id, message, amend, reword }) =>
        changes(Effect.map(tab.commit(id, message, { amend: amend ?? false, reword: reword ?? false }), (head) => ({ head }))),
      "git.stash": ({ id, ...request }) => changes(Effect.map(tab.stash(id, request), (output) => ({ output }))),
      "git.reset": ({ id, rev, mode }) => changes(tab.reset(id, rev, mode)),
      "checkpoints.turns": ({ task_id }) => checkpoints.turns(task_id).pipe(Effect.catchTags({ TaskNotFound: taskNotFound, CheckpointFailed: gitUnavailable })),
      "checkpoints.turnDiff": ({ task_id, from, to }) =>
        checkpoints.turnDiff(task_id, from, to).pipe(
          Effect.catchTags({
            TaskNotFound: taskNotFound,
            CheckpointNotFound: (e) => Effect.fail(new NotFound({ what: "checkpoint", id: String(e.n) })),
            CheckpointInvalid: invalidOf,
            RewindRefused: conflictOf,
            CheckpointFailed: gitUnavailable,
          }),
        ),
      "checkpoints.rewind": ({ task_id, message_id, conversation, branch }) =>
        checkpoints
          .rewind(task_id, message_id, { conversation: conversation ?? false, branch: branch ?? false })
          .pipe(Effect.catchTags({ TaskNotFound: taskNotFound, CheckpointInvalid: invalidOf, RewindRefused: conflictOf, CheckpointFailed: gitUnavailable })),
      "checkpoints.cancelRewind": ({ task_id }) => checkpoints.cancelRewind(task_id).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
    })
  }),
)
