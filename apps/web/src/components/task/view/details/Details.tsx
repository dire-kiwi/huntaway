import { isAssistant, taskLabels, type HostTask as Task } from "@huntaway/client"
import { clsx } from "clsx"
import { TaskId, type TaskPatch } from "@huntaway/contracts"
import { ArrowRightLeft, Copy, GitBranch, Loader2, Trash2 } from "lucide-react"
import { useState } from "react"
import { useBoard } from "../../../../state/board"
import { exitError, useMutation } from "../../../../state/mutation"
import { useProject } from "../../../boardHelpers"
import { Dependencies } from "../../../board/Dependencies"
import { IncomingSection, MergesIntoSection, useIncoming } from "../../../board/MergesInto"
import { levelsTitle, stackedBelowId, stackedOnTitle, useLevels } from "../../../board/StackedOn"
import { LevelsSection, StackedOnSection } from "../../../board/stackSections"
// HE-51
import { marksMergeWork, MergeWorkLine } from "../../../board/MergeWork"
import { Button, PrIcon, PreviewDot, showsPreview, Toggle } from "../../../ui"
import { LinkedTasks, usesAsana } from "../../ExternalLinks"
import { TitleSection } from "../Title"
import { MoveTaskModal } from "../../../layout/MoveTaskModal"
import type { Mode } from "../layout"
import { AgentSection } from "./AgentSection"
import { DescriptionSection } from "./DescriptionSection"
import { FailedChecks } from "./FailedChecks"
import { LabelsSection } from "./LabelsSection"
import { DeleteTaskModal, TeardownModal } from "./Modals"
import { Row, Section, TextInput } from "./Section"
import { StartFromRow } from "./StartFromRow"
import { StatusSection } from "./StatusSection"
import { CreatedTasksSection, FanoutSection, SetSection } from "./TaskLists"
import { taskFacts } from "./taskFacts"
import { TodosSection } from "./TodosSection"
import { TrackedWork } from "./TrackedWork"
// HE-34
import { PluginSections } from "./PluginSections"
// HE-148
import { ImagesSection } from "./ImagesSection"
// 6.7
import { RulesSection } from "../../ApprovalRules"
// 6.6
import { useWorkflowRuns, WorkflowsList } from "../../Workflows"

// Step 1 (docs/plan/09-frontend.md). Subprojects were a legacy branch and are gone. The task's workflows (6.6), the
// assistant's approval rules (6.7), the stack sections "Stacked on" and "Landing after this" (4.8) and the Asana links
// (6.11) are back.

/**
 * The Details tab (HE-31): everything about the task that's set by hand, with what the column beside the thread shows
 * (KeyItems.tsx), so a view too narrow for that column has it all here. With `columns` the title and the description
 * have the tab to themselves, and the rest is in the column beside it (DetailsSide); without, it's one list, the status
 * first, as it's what a phone moves a task with.
 */
export function DetailsTab({ task, mode, columns }: { task: Task; mode: Mode; columns: boolean }) {
  // The same elements either way, so a view that's widened (a side panel expanded) keeps what's being edited.
  return (
    <div className="h-full overflow-y-auto" data-details>
      {!columns && <Status task={task} />}
      <div className={clsx(columns && "mx-auto max-w-3xl py-1")}>
        <TitleSection task={task} />
        {/* The assistant's is the conversation itself. */}
        {!isAssistant(task) && <DescriptionSection task={task} large={columns} />}
      </div>
      {!columns && <DetailsRest task={task} mode={mode} />}
    </div>
  )
}

/** Beside the Details tab where there's room, in the key items' place: the task's status, and everything else set by hand. */
export function DetailsSide({ task, mode, className }: { task: Task; mode: Mode; className: string }) {
  return (
    <aside className={className}>
      <Status task={task} />
      <DetailsRest task={task} mode={mode} />
    </aside>
  )
}

/** The task's status, to move it on. The threads that last (the assistant's, the pens') aren't moved between columns. */
function Status({ task }: { task: Task }) {
  const host = useBoard((s) => s.hosts.find((h) => h.id === task.host_id))
  return taskFacts(task).lasting ? null : <StatusSection task={task} host={host} />
}

/** The details after the task's status, title and description. */
function DetailsRest({ task, mode }: { task: Task; mode: Mode }) {
  const project = useProject(task.project_id)
  const asana = usesAsana(useBoard((s) => s.profiles.find((p) => p.host_id === task.host_id && p.id === task.profile_id)))
  const { groupTask, scratch, pensThread, penThread, stackThread, learningThread, assistant, lasting, code, showMergesInto } = taskFacts(task)
  const bottom = useBoard((s) => (stackThread && task.parent_id ? s.tasks[task.parent_id] : undefined))
  const pen = useBoard((s) => (penThread ? s.pens.find((p) => p.host_id === task.host_id && p.thread_id === task.id) : undefined))
  // What went wrong with each part, until it's tried again.
  const [errs, setErrs] = useState<Partial<Record<"worktree" | "preview" | "pr", string>>>({})
  const setErr = (part: keyof typeof errs, msg: string | null) =>
    setErrs((e) => {
      const next = { ...e }
      if (msg === null) delete next[part]
      else next[part] = msg
      return next
    })
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [teardown, setTeardown] = useState(false)
  const [moving, setMoving] = useState(false)
  const [, update] = useMutation("tasks.update")
  /** Changes the task, and says why it couldn't under `part`. */
  const change = (part: keyof typeof errs, patch: TaskPatch, clear: boolean) => {
    if (clear) setErr(part, null)
    void update(task.host_id, { id: task.id, patch }).then((exit) => {
      const why = exitError(exit)
      if (why !== null) setErr(part, why)
    })
  }
  // A worktree being set up from here (the button's, until the call ends).
  const [{ busy: wtBusy }, setupWorktree] = useMutation("git.setupWorktree")
  const setUp = () => {
    setErr("worktree", null)
    void setupWorktree(task.host_id, { id: TaskId.make(task.id) }).then((exit) => {
      const why = exitError(exit)
      if (why !== null) setErr("worktree", why)
    })
  }

  const incoming = useIncoming(task.id)
  const workflows = useWorkflowRuns(task)
  // The stack levels on it, and the one it's stacked on (API 142), apart from what it merges into.
  const levels = useLevels(task.id)

  return (
    <>
      {assistant && <TrackedWork task={task} />}

      <TodosSection task={task} />

      {/* With Asana turned off for the profile, only to show (and unlink) the links it has. */}
      {task.kind === "task" && ((asana && !lasting) || task.external_links.length > 0) && (
        <Section title="Asana">
          <LinkedTasks task={task} canLink={asana} />
        </Section>
      )}

      {task.fanout_id && <FanoutSection task={task} />}

      <SetSection task={task} />

      {(groupTask || taskLabels(task).includes("plan")) && <CreatedTasksSection task={task} />}

      {task.kind === "task" && !assistant && <LabelsSection task={task} />}

      {scratch && (
        <Section title="Scratch">
          <div className="space-y-1">
            <div className="text-[12.5px] text-muted">
              {task.project_id
                ? "Its agent works in the task's own folder, with no worktree, and reads the repository."
                : `In no project: its agent works in ${task.work_dir ? "this folder" : "the task's own folder"}, with no repository.`}
            </div>
            {task.work_dir && (
              <Row label="Folder">
                <span className="font-mono text-[11px] break-all">{task.work_dir}</span>
              </Row>
            )}
          </div>
        </Section>
      )}

      {pensThread && (
        <Section title="Pens thread">
          <div className="text-[12.5px] text-muted">
            This profile's pens thread: one lasting conversation that arranges the pens, the tabs over the profile's board. Tell it what you're working on and
            it sets them up; it doesn't change the tasks themselves unless you ask.
          </div>
        </Section>
      )}

      {penThread && (
        <Section title="Pen thread">
          <div className="text-[12.5px] text-muted">
            {pen ? `The ${pen.name} pen's own thread` : "The thread of a pen that's gone"}: one lasting conversation about the pen's tasks. Its agent is told
            which tasks are in the pen, puts the tasks it creates there, and keeps notes on what the pen is for. It's renamed with the pen, and deleted with it.
          </div>
        </Section>
      )}

      {stackThread && (
        <Section title="Stack thread">
          <div className="text-[12.5px] text-muted">
            {bottom ? `The own thread of the stack that starts with ${bottom.title}` : "The thread of a stack that's gone"}: one lasting conversation that
            manages the stack as a whole. Message it to restack the levels onto each other, push them or set their pull requests right; the levels&apos; agents
            hand it that work too. Its agent is told the levels, their branches and worktrees each time it starts.
          </div>
        </Section>
      )}

      {learningThread && (
        <Section title="Learning thread">
          <div className="text-[12.5px] text-muted">
            A learning subject&apos;s thread: one lasting conversation in which its agent teaches you the subject and questions you on it.{" "}
            {task.project_id
              ? "It reads the project's repository without changing it"
              : "Its subject isn't a part of a project, so it teaches from sources it finds and reads"}
            , and the board keeps the record of what you were asked outside the conversation, so /new loses nothing. It&apos;s on the{" "}
            {task.project_id ? "project" : "profile"}&apos;s Learn page, and removing the subject deletes it.
          </div>
        </Section>
      )}

      {assistant && (
        <Section title="Rules" collapsible="rules">
          <RulesSection task={task} />
        </Section>
      )}

      {task.kind === "task" && !groupTask && !scratch && !lasting && (
        <Section title="Depends on">
          <Dependencies task={task} project={project} />
        </Section>
      )}

      {!lasting && (
        <Section
          title="Preview"
          right={showsPreview(task) && task.preview_url && <PreviewDot url={task.preview_url} host={task.host_id} label className="text-[11.5px] text-faint" />}
        >
          <TextInput
            value={task.preview_url ?? null}
            placeholder="https://… (where to try this task)"
            onSave={(url) => change("preview", { preview_url: url || null }, true)}
          />
          {errs.preview && <div className="mt-2 rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300">{errs.preview}</div>}
        </Section>
      )}

      {!!workflows?.workflows.length && (
        <Section title="Workflows">
          <WorkflowsList task={task} />
        </Section>
      )}

      <PluginSections task={task} />

      <ImagesSection task={task} />

      {task.kind === "task" && code && (
        <Section title="Pull request" right={task.pr_url && <PrIcon url={task.pr_url} label className="text-[11.5px] text-faint" />}>
          <TextInput
            value={task.pr_url ?? null}
            placeholder="https://… (found with gh once the agent opens one)"
            onSave={(url) => change("pr", { pr_url: url || null }, true)}
          />
          {errs.pr && <div className="mt-2 rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300">{errs.pr}</div>}
          <FailedChecks task={task} />
        </Section>
      )}

      {/* A stack level that's merging or done says where it goes under "Stacked on" (or "Lands after") instead. */}
      {showMergesInto && !(stackedBelowId(task) && (task.merging || task.status === "done")) && (
        <Section title="Merges into">
          <MergesIntoSection task={task} project={project} />
        </Section>
      )}

      {incoming.length > 0 && (
        <Section title="Merging into this">
          <IncomingSection task={task} project={project} />
        </Section>
      )}

      {stackedBelowId(task) && (
        <Section title={stackedOnTitle(task)}>
          <StackedOnSection task={task} project={project} />
        </Section>
      )}

      {levels.length > 0 && (
        <Section title={levelsTitle(levels)}>
          <LevelsSection task={task} project={project} />
        </Section>
      )}

      {code && (
        <Section title="Worktree">
          {!task.use_worktree && task.worktree_state === "none" ? (
            <div className="space-y-2">
              <div className="text-[12.5px] text-muted">Runs directly in the project repository.</div>
              {project?.use_worktrees !== undefined && project.is_git && (
                <Toggle checked={false} onChange={(v) => change("worktree", { use_worktree: v }, false)} label="Use a worktree" />
              )}
            </div>
          ) : (
            <div className="space-y-1">
              <Row label="State">
                <span
                  className={clsx(
                    task.worktree_state === "ready" && "text-emerald-300",
                    task.worktree_state === "error" && "text-red-300",
                    (task.worktree_state === "setting_up" || task.worktree_state === "tearing_down") && "text-st-progress",
                  )}
                >
                  {task.worktree_state === "none"
                    ? task.branch
                      ? "removed (set up again on the next run)"
                      : "not created (created on first run)"
                    : task.worktree_state.replace("_", " ")}
                </span>
              </Row>
              {task.branch && (
                <Row label="Branch">
                  <span className="font-mono text-[11.5px] break-all">
                    <GitBranch size={11} className="mr-1 inline align-[-1px]" />
                    {task.branch}
                  </span>
                </Row>
              )}
              {marksMergeWork(task) && (
                <Row label="To merge">
                  <MergeWorkLine task={task} />
                </Row>
              )}
              {task.base_branch && (
                <Row label="Base">
                  <span className="font-mono text-[11.5px]">{task.base_branch}</span>
                </Row>
              )}
              <StartFromRow task={task} project={project} onError={(e) => setErr("worktree", e)} />
              {task.worktree_path && (
                <Row label="Path">
                  <span className="group flex items-start gap-1 font-mono text-[11px]">
                    <span className="break-all">{task.worktree_path}</span>
                    <button
                      className="shrink-0 text-faint hover:text-fg"
                      onClick={() => void navigator.clipboard?.writeText(task.worktree_path ?? "")}
                      title="Copy path"
                    >
                      <Copy size={11} />
                    </button>
                  </span>
                </Row>
              )}
              {task.worktree_error && (
                <div className="rounded bg-red-500/10 p-2 font-mono text-[11px] whitespace-pre-wrap text-red-300">{task.worktree_error}</div>
              )}
              <div className="flex flex-wrap gap-2 pt-2">
                {task.worktree_state !== "ready" && (
                  <Button size="sm" disabled={wtBusy || task.running} onClick={setUp}>
                    {wtBusy ? <Loader2 size={12} className="animate-spin" /> : null} Set up
                  </Button>
                )}
                {task.worktree_state === "ready" && (
                  <Button size="sm" disabled={wtBusy || task.running} onClick={() => setTeardown(true)}>
                    Tear down…
                  </Button>
                )}
                {task.worktree_state === "none" && (
                  <Button size="sm" variant="ghost" onClick={() => change("worktree", { use_worktree: false }, false)}>
                    Don't use a worktree
                  </Button>
                )}
              </div>
            </div>
          )}
          {errs.worktree && <div className="mt-2 rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300">{errs.worktree}</div>}
        </Section>
      )}

      <AgentSection task={task} />

      {/* The assistant lasts: it can't be deleted. The threads that last aren't moved to another project (HE-110). */}
      {!assistant && (
        <div className="flex flex-wrap gap-2 px-4 py-4">
          {task.kind === "task" && !lasting && (
            <Button size="sm" onClick={() => setMoving(true)}>
              <ArrowRightLeft size={12} /> Move to project…
            </Button>
          )}
          <Button size="sm" variant="danger" onClick={() => setConfirmDelete(true)}>
            <Trash2 size={12} /> Delete task
          </Button>
        </div>
      )}

      {moving && <MoveTaskModal task={task} onClose={() => setMoving(false)} />}
      {teardown && <TeardownModal task={task} onClose={() => setTeardown(false)} />}
      {confirmDelete && <DeleteTaskModal task={task} mode={mode} onClose={() => setConfirmDelete(false)} />}
    </>
  )
}
