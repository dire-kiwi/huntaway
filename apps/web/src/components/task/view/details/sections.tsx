import { useAtomValue } from "@effect/atom-react"
import {
  documentsOnly,
  failedChecks,
  hostHas,
  LABELS,
  prChecks,
  query,
  splitAttachments,
  taskLabels,
  type DocumentType,
  type HostProject as Project,
  type HostTask as Task,
} from "@huntaway/client"
import { AgentConfigId, Capability, TaskId, type ProjectId, type StartFrom } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { CircleX, Loader2 } from "lucide-react"
import { useMemo, useState } from "react"
import { useBoard } from "../../../../state/board"
import { exitError, useMutation } from "../../../../state/mutation"
import { navigate } from "../../../../state/route"
import { withKeys } from "../../../board/ConfirmTodos"
import { IncomingSection, MergesIntoSection, useIncoming } from "../../../board/MergesInto"
import { levelsTitle, stackedBelowId, stackedOnTitle, useLevels } from "../../../board/StackedOn"
import { LevelsSection, StackedOnSection } from "../../../board/stackSections"
import { isGroupTask, useHost } from "../../../boardHelpers"
import { GeneratedImage } from "../../../images/GeneratedImage"
import { subagentCounts, SubagentItems, useSubagentList } from "../../../layout/AgentsPill"
import { PluginFrame } from "../../../plugins/PluginFrame"
import { usePlugins } from "../../../plugins/usePlugins"
import {
  ActivityTime,
  Ago,
  Button,
  cost,
  ErrorBox,
  isSubmitShortcut,
  localeString,
  plural,
  resultValue,
  Select,
  SUBMIT_KEYS,
  Textarea,
  waitTitle,
} from "../../../ui"
import { AgentMark } from "../../../ui/AgentIcon"
import { AttachmentList } from "../../Attachments"
import { LABEL_INFO } from "../../documentInfo"
import { Markdown } from "../../thread/Markdown"
import { useThreadConfig } from "../hooks"
import { Row, Section, TextInput } from "./Section"
import { taskFacts } from "./taskFacts"

export function TodosSection({ task }: { task: Task }) {
  const todos = task.todos ?? []
  if (!todos.length) return null
  const done = todos.filter((t) => t.status === "completed").length
  return (
    <Section
      title="Todo list"
      right={
        <span className="text-[11.5px] text-faint">
          {done}/{todos.length}
        </span>
      }
    >
      <ul className="space-y-1 text-[12.5px] leading-snug" aria-label="Todo list">
        {withKeys(todos).map(({ item: t, key }) => (
          <li
            key={key}
            className={clsx("flex gap-1.5", t.status === "completed" ? "text-faint line-through" : t.status === "in_progress" ? "text-fg" : "text-muted")}
          >
            <span className="shrink-0">{t.status === "completed" ? "✓" : t.status === "in_progress" ? "◐" : "○"}</span>
            <span className="min-w-0 break-words">{t.text}</span>
          </li>
        ))}
      </ul>
    </Section>
  )
}

export function SubagentsSection({
  task,
  onReveal,
}: {
  task: { readonly host_id: string; readonly id: string; readonly running: boolean }
  onReveal?: (() => void) | undefined
}) {
  const { list, running, settled } = useSubagentList(task)
  if (!list.length) return null
  return (
    <Section title="Subagents" collapsible="subagents" open right={<span className="text-[11.5px] text-faint">{subagentCounts(running, settled)}</span>}>
      <div className="-mx-2 max-h-80 overflow-y-auto" data-subagents>
        <SubagentItems task={task} list={list} onReveal={onReveal} />
      </div>
    </Section>
  )
}

function PluginSection({ task, plugin, title }: { task: Task; plugin: string; title: string }) {
  const [empty, setEmpty] = useState(true)
  const frame = <PluginFrame host={task.host_id} plugin={plugin} slot="task" taskId={task.id} onEmpty={setEmpty} />
  return empty ? <div hidden>{frame}</div> : <Section title={title}>{frame}</Section>
}

export function PluginSections({ task }: { task: Task }) {
  const plugins = usePlugins(task.host_id).filter((p) => p.task && p.error === null)
  return (
    <>
      {plugins.map((p) => (
        <PluginSection key={p.id} task={task} plugin={p.id} title={p.name} />
      ))}
    </>
  )
}

function AttachedImages({ task, projectId }: { task: Task; projectId: ProjectId }) {
  const images = resultValue(useAtomValue(query("images.ofTask", task.host_id, { task_id: TaskId.make(task.id) })))
  if (!images?.length) return null
  return (
    <Section
      title="Images"
      right={
        <button className="text-[11.5px] text-faint hover:text-fg" onClick={() => navigate({ name: "images", projectId })}>
          Gallery
        </button>
      }
    >
      <div className="grid grid-cols-3 gap-2" data-task-images>
        {images.map((i) => (
          <GeneratedImage key={i.id} hostId={task.host_id} file={i} title={i.title} prompt={i.prompt} className="aspect-square w-full" />
        ))}
      </div>
    </Section>
  )
}

export function ImagesSection({ task }: { task: Task }) {
  const has = useBoard((s) =>
    hostHas(
      s.hosts.find((h) => h.id === task.host_id),
      Capability.images,
    ),
  )
  return has && task.kind === "task" && task.project_id !== null ? <AttachedImages task={task} projectId={task.project_id} /> : null
}

export function LabelsSection({ task }: { task: Task }) {
  const labels = taskLabels(task)
  const docsOnly = documentsOnly(task)
  const [{ error }, update] = useMutation("tasks.update")
  const toggle = (l: DocumentType) => {
    const next = labels.includes(l) ? labels.filter((x) => x !== l) : LABELS.filter((x) => x === l || labels.includes(x))
    void update(task.host_id, { id: task.id, patch: { labels: next } })
  }
  const where = isGroupTask(task) ? "group's repositories" : "project's repository"
  return (
    <Section title="Labels">
      <div className="space-y-2">
        <div className="flex flex-wrap gap-1">
          {LABEL_INFO.map((i) => {
            const on = labels.includes(i.id)
            return (
              <button
                key={i.id}
                onClick={() => toggle(i.id)}
                aria-pressed={on}
                title={`${on ? "Take off" : "Add"} the ${i.label.toLowerCase()} label: ${i.hint}`}
                className={clsx(
                  "flex h-6 items-center gap-1 rounded-md border px-2 text-[12px]",
                  on ? "border-accent/50 bg-accent/10 text-accent" : "border-line text-muted hover:border-line-strong hover:text-fg",
                )}
              >
                {i.icon} {i.label}
              </button>
            )
          })}
        </div>
        <div className="text-[12.5px] text-muted">
          {docsOnly
            ? `Rather than changing code, its agent makes ${labels.length ? "a document for each label" : "a document for each label it's given"}, reading the ${where}, and publishes it with docs.`
            : labels.length
              ? "Besides its other work, its agent makes a document for each label, publishes it with docs and links it in the thread."
              : "A label has its agent make a document besides its other work: a plan to agree on first, an artifact or a diagram, published with docs and linked in the thread."}
          {task.running && " A label changed while its agent works reaches it the next time it starts."}
        </div>
        {error !== null && <ErrorBox>Couldn't change the labels: {error}</ErrorBox>}
      </div>
    </Section>
  )
}

function startFromText(sf: StartFrom | null | undefined, other: Task | undefined, project?: Project | null): string | null {
  if (!sf) return null
  if (sf.type === "branch") return sf.branch
  if (sf.type === "task") return other ? `${project?.key ?? "T"}-${other.number}` : "a deleted task"
  return sf.type === "pull_request" ? (sf.repo ? `https://github.com/${sf.repo}/pull/${sf.number}` : `#${sf.number}`) : sf.commit
}

export function StartFromRow({ task, project, onError }: { task: Task; project?: Project | null | undefined; onError: (e: string | null) => void }) {
  const other = useBoard((s) => (task.start_from?.type === "task" ? s.tasks[task.start_from.task_id] : undefined))
  const [, update] = useMutation("tasks.update")
  const text = startFromText(task.start_from, other, project)
  if (task.parent_id) return null
  if (task.branch || !["none", "error"].includes(task.worktree_state))
    return text ? (
      <Row label="Started from">
        <span className="font-mono text-[11.5px] break-all">{text}</span>
      </Row>
    ) : null
  return (
    <Row label="Starts from">
      <TextInput
        value={text}
        placeholder={`${task.base_branch || project?.base_branch || "the base branch"}, or a task, branch, #PR or commit`}
        onSave={(v) => {
          onError(null)
          void update(task.host_id, { id: task.id, patch: { start_from: v || null } }).then((exit) => {
            const why = exitError(exit)
            if (why !== null) onError(`Couldn't change where it starts from: ${why}`)
          })
        }}
      />
    </Row>
  )
}

export function AgentSection({ task }: { task: Task }) {
  const hostCount = useBoard((s) => s.hosts.length)
  const host = useHost(task.host_id)
  const { current, available } = useThreadConfig(task)
  const [{ error: err }, update] = useMutation("tasks.update")
  const options = current && !available.some((c) => c.id === current.id) ? [current, ...available] : available
  const canChange = !task.session_id && !task.running && options.length > 1
  return (
    <Section title="Agent" collapsible="agent">
      {hostCount > 1 && <Row label="Host">{host?.name ?? task.host_id.slice(0, 8)}</Row>}
      <Row label="Session">{task.session_id ? <span className="font-mono text-[11px]">{task.session_id}</span> : "—"}</Row>
      {task.running && task.run_started_at && (
        <Row label="Working">
          <ActivityTime task={task} />
        </Row>
      )}
      {task.running && task.agent_wait && <Row label="Waiting">{waitTitle(task.agent_wait)}</Row>}
      <Row label="Cost">{cost(task.cost_usd) ?? "—"}</Row>
      {current ? (
        <Row label="Config">
          {canChange ? (
            <Select
              className="h-6 rounded border border-line bg-panel px-1 text-[12px] text-fg outline-none"
              value={current.id}
              onChange={(v) => void update(task.host_id, { id: task.id, patch: { claude_config_id: AgentConfigId.make(v) } })}
            >
              {options.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.name}
                </option>
              ))}
            </Select>
          ) : (
            <span className="flex items-center gap-1.5" title={current.config_dir}>
              {current.name}
              <AgentMark agent={current.agent} />
            </span>
          )}
          {err && <div className="text-[11.5px] text-red-400">{err}</div>}
        </Row>
      ) : task.session_id ? (
        <Row label="Config">Claude's default config</Row>
      ) : null}
      {task.auto_allow.length > 0 && <Row label="Allowed">{task.auto_allow.join(", ")}</Row>}
      <Row label="Created">
        <Ago at={task.created_at} />
      </Row>
    </Section>
  )
}

export function DescriptionSection({ task, large }: { task: Task; large?: boolean | undefined }) {
  const [editing, setEditing] = useState(false)
  const [desc, setDesc] = useState(task.description)
  const [base, setBase] = useState(task.description)
  const [err, setErr] = useState<string | null>(null)
  const [, update] = useMutation("tasks.update")
  const { text: body, files } = useMemo(() => splitAttachments(task.description), [task.description])
  const save = () => {
    setErr(null)
    void update(task.host_id, { id: task.id, patch: { description: desc } }).then((exit) => {
      const why = exitError(exit)
      if (Exit.isSuccess(exit)) setEditing(false)
      else if (why !== null) setErr(`Couldn't save the description: ${why}`)
    })
  }
  return (
    <Section
      title="Description"
      right={
        !editing && (
          <button
            className="text-[11.5px] text-faint hover:text-fg"
            aria-label="Edit description"
            onClick={() => {
              setDesc(task.description)
              setBase(task.description)
              setErr(null)
              setEditing(true)
            }}
          >
            Edit
          </button>
        )
      }
    >
      {editing ? (
        <div className="space-y-2" data-draft={desc !== task.description || undefined}>
          <Textarea
            rows={large ? 18 : 10}
            value={desc}
            onChange={(e) => setDesc(e.target.value)}
            onKeyDown={(e) => {
              if (!isSubmitShortcut(e)) return
              e.preventDefault()
              save()
            }}
            autoFocus
          />
          {task.description !== base && (
            <div className="text-[11.5px] text-amber-200/90">It was changed while you were editing it: saving replaces that change.</div>
          )}
          {err && <ErrorBox>{err}</ErrorBox>}
          <div className="flex justify-end gap-2">
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setDesc(task.description)
                setErr(null)
                setEditing(false)
              }}
            >
              Cancel
            </Button>
            <Button size="sm" variant="primary" onClick={save}>
              Save <span className="font-normal text-white/60 touch:hidden">{SUBMIT_KEYS}</span>
            </Button>
          </div>
        </div>
      ) : task.description.trim() ? (
        <div className={large ? "text-[13.5px]" : "text-[12.5px]"}>
          <Markdown text={body} />
          <AttachmentList hostId={task.host_id} files={files} className={clsx(body && "mt-2")} />
        </div>
      ) : (
        <div className="text-[12.5px] text-faint">No description.</div>
      )}
    </Section>
  )
}

export function FailedChecks({ task }: { task: Task }) {
  const [{ busy, error }, fixChecks] = useMutation("tasks.fixChecks")
  const [sent, setSent] = useState<string | null>(null)
  if (!task.pr_url || task.status === "done") return null
  const checks = failedChecks(task)
  const button = (
    <Button
      size="sm"
      disabled={busy}
      onClick={() =>
        void fixChecks(task.host_id, { id: task.id }).then((exit) => {
          if (Exit.isSuccess(exit)) setSent(exit.value.pr_checks?.head ?? null)
        })
      }
      title="Read the pull request's checks now and send the agent the failed ones, with the ends of their logs, asking it to fix them and push"
    >
      {busy && <Loader2 size={12} className="animate-spin" />}
      Fix broken checks
    </Button>
  )
  if (!checks) {
    const last = prChecks(task)
    return (
      <div className="mt-2 space-y-2" data-checks="none">
        <div className="flex items-center gap-2">
          {button}
          <span className="text-[11px] text-faint">
            {last ? (
              <>
                Checks {last.outcome} on <span className="font-mono">{last.head.slice(0, 7)}</span> as last read, <Ago at={last.since} />
              </>
            ) : (
              "Reads the pull request's checks now"
            )}
          </span>
        </div>
        {error && <ErrorBox>{error}</ErrorBox>}
      </div>
    )
  }
  const n = checks.failed.length + checks.more_failed
  return (
    <div className="mt-2 rounded-md border border-red-500/20 bg-red-500/[0.06] p-2 text-[12px]">
      <div className="flex items-center gap-1.5 text-red-300">
        <CircleX size={12} className="shrink-0" />
        <span>
          {plural(n, "check")} failed on <span className="font-mono text-[11.5px]">{checks.head.slice(0, 7)}</span>
        </span>
        <span className="ml-auto shrink-0 text-[11px] text-faint">
          <Ago at={checks.since} title={`Read from GitHub ${localeString(checks.since)} or since`} />
        </span>
      </div>
      <ul className="mt-1.5 space-y-0.5">
        {checks.failed.map((c) => (
          <li key={`${c.name}\n${c.url ?? ""}`} className="flex min-w-0 items-baseline gap-1.5">
            {c.url ? (
              <a href={c.url} target="_blank" rel="noreferrer" className="truncate text-fg hover:underline">
                {c.name}
              </a>
            ) : (
              <span className="truncate text-fg">{c.name}</span>
            )}
            <span className="shrink-0 text-[11px] text-faint">{c.conclusion.replace(/_/g, " ")}</span>
          </li>
        ))}
        {checks.more_failed > 0 && <li className="text-faint">and {checks.more_failed} more</li>}
      </ul>
      <div className="mt-2 flex items-center gap-2">
        {button}
        {sent === checks.head && <span className="text-[11px] text-muted">Sent to the agent</span>}
        {checks.pending > 0 && <span className="ml-auto text-[11px] text-faint">{checks.pending} still running</span>}
      </div>
      {error && <ErrorBox className="mt-2">{error}</ErrorBox>}
    </div>
  )
}

export function MergeStackSections({ task, project, onlyWhenSet }: { task: Task; project: Project | undefined; onlyWhenSet?: boolean }) {
  const { showMergesInto } = taskFacts(task)
  const incoming = useIncoming(task.id)
  const levels = useLevels(task.id)
  const stackedBelow = stackedBelowId(task)
  return (
    <>
      {showMergesInto && (!onlyWhenSet || !!task.merges_into) && !(stackedBelow && (task.merging || task.status === "done")) && (
        <Section title="Merges into">
          <MergesIntoSection task={task} project={project} />
        </Section>
      )}
      {incoming.length > 0 && (
        <Section title="Merging into this">
          <IncomingSection task={task} project={project} />
        </Section>
      )}
      {stackedBelow && (
        <Section title={stackedOnTitle(task)}>
          <StackedOnSection task={task} project={project} />
        </Section>
      )}
      {levels.length > 0 && (
        <Section title={levelsTitle(levels)}>
          <LevelsSection task={task} project={project} />
        </Section>
      )}
    </>
  )
}
