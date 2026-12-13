import { hostStatuses, taskLabels, type HostTask as Task } from "@huntaway/client"
import { clsx } from "clsx"
import { useBoard } from "../../../../state/board"
import { Dependencies } from "../../../board/Dependencies"
import { MergeWorkLine } from "../../../board/MergeWork"
import { useProject } from "../../../boardHelpers"
import { ActivityTime, BranchIcon, cost, ErrorBox, PrIcon, PreviewDot, ResolutionBadge, RunningDot, StatusIcon } from "../../../ui"
import { useWorkflowRuns, WorkflowsList } from "../../Workflows"
import { Section } from "./Section"
import { FailedChecks, ImagesSection, MergeStackSections, PluginSections, SubagentsSection, TodosSection } from "./sections"
import { StatusNotes } from "./StatusSection"
import { taskFacts } from "./taskFacts"
import { CreatedTasksSection, FanoutSection, SetSection } from "./TaskLists"
import { TrackedWork } from "./TrackedWork"

export function KeyItems({ task, className, onReveal }: { task: Task; className: string; onReveal?: (() => void) | undefined }) {
  const project = useProject(task.project_id)
  const host = useBoard((s) => s.hosts.find((h) => h.id === task.host_id))
  const { groupTask, assistant, lasting, code } = taskFacts(task)
  const workflows = useWorkflowRuns(task)
  const status = hostStatuses(host).find((s) => s.id === task.status)?.label ?? task.status
  const spent = cost(task.cost_usd)
  const worktreeBusy = task.worktree_state === "setting_up" || task.worktree_state === "tearing_down"
  return (
    <aside className={className} data-key-items>
      {!lasting && (
        <Section title="Status">
          <div className="flex items-center gap-2 text-[12.5px] text-fg" data-status={task.status}>
            <StatusIcon status={task.status} size={13} />
            <span className="min-w-0 truncate">{status}</span>
            <span className="text-[11.5px]">
              <ResolutionBadge task={task} />
            </span>
            <span className="ml-auto flex shrink-0 items-center gap-1.5 text-[11.5px] text-faint">
              {task.running && <RunningDot />}
              <ActivityTime task={task} />
              {spent && <span title="What its agent has cost">· {spent}</span>}
            </span>
          </div>
          <StatusNotes task={task} />
        </Section>
      )}
      {assistant && <TrackedWork task={task} />}
      <TodosSection task={task} />
      <SubagentsSection task={task} onReveal={onReveal} />
      {task.kind === "task" && code && task.pr_url && (
        <Section title="Pull request">
          <PrIcon url={task.pr_url} label className="text-[12.5px] text-fg" />
          <FailedChecks task={task} />
        </Section>
      )}
      {!lasting && task.preview_url && (
        <Section title="Preview">
          <div className="flex min-w-0 items-center gap-2 text-[12.5px]">
            <PreviewDot url={task.preview_url} host={task.host_id} />
            <a href={task.preview_url} target="_blank" rel="noreferrer" className="min-w-0 truncate text-fg hover:underline">
              {task.preview_url.replace(/^https?:\/\//, "")}
            </a>
          </div>
        </Section>
      )}
      {!!workflows?.workflows.length && (
        <Section title="Workflows">
          <WorkflowsList task={task} />
        </Section>
      )}
      <PluginSections task={task} />
      <ImagesSection task={task} />
      {task.fanout_id && <FanoutSection task={task} />}
      <SetSection task={task} />
      {(groupTask || taskLabels(task).includes("plan")) && <CreatedTasksSection task={task} />}
      {task.kind === "task" && code && !!task.depends_on?.length && (
        <Section title="Depends on">
          <Dependencies task={task} project={project} listOnly />
        </Section>
      )}
      <MergeStackSections task={task} project={project} onlyWhenSet />
      {code && (task.branch || task.worktree_error) && (
        <Section title="Branch">
          {task.branch && (
            <div className="flex items-start gap-1.5 font-mono text-[11.5px] text-muted">
              <BranchIcon branch={task.branch} className="mt-0.5 text-faint" />
              <span className="min-w-0 break-all">{task.branch}</span>
            </div>
          )}
          <MergeWorkLine task={task} className="mt-1.5" />
          {(worktreeBusy || task.worktree_state === "error") && (
            <div className={clsx("mt-1.5 text-[12px]", worktreeBusy ? "text-st-progress" : "text-red-300")}>
              Worktree {task.worktree_state.replace("_", " ")}
            </div>
          )}
          {task.worktree_error && <ErrorBox className="mt-1.5 font-mono text-[11px]">{task.worktree_error}</ErrorBox>}
        </Section>
      )}
    </aside>
  )
}
