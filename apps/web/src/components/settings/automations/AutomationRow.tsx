import { useAtomValue } from "@effect/atom-react"
import { automationRunsAtom, type HostProject as Project } from "@huntaway/client"
import type { Automation, AutomationRun, AutomationRunStatus } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit, Option, Schema } from "effect"
import { ChevronDown, ChevronRight, Clock, Play, Trash2, Webhook } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useBoard } from "../../../state/board"
import { useMutation } from "../../../state/mutation"
import { openTask } from "../../../state/route"
import { Button, Field, Input, localeString, Modal, ModalFooter, SUBMIT_KEYS, Textarea, timeAgo, Toggle, useDraft } from "../../ui"
import { localTime, timeUntil, triggerText, usd, type TimeZone } from "./text"

const STATUS: Record<AutomationRunStatus, [string, string]> = {
  ok: ["Ran", "text-emerald-400"],
  failed: ["Failed", "text-red-400"],
  rejected: ["Rejected", "text-red-400"],
  running: ["Running", "text-st-progress"],
  pending: ["Waiting to coalesce", "text-st-progress"],
  coalesced: ["Coalesced", "text-muted"],
  skipped: ["Skipped", "text-st-attention"],
  filtered: ["Filtered out", "text-faint"],
  duplicate: ["Duplicate", "text-faint"],
}
const OUTCOME: Record<NonNullable<AutomationRun["outcome"]>, [string, string]> = {
  quiet: ["Quiet", "text-faint"],
  reported: ["Reported", "text-emerald-400"],
  asked: ["Waiting for you", "text-st-attention"],
  stopped: ["Stopped", "text-muted"],
  failed: ["Failed", "text-red-400"],
}
const SOURCE_LABEL: Record<AutomationRun["source"], string> = { schedule: "Schedule", webhook: "Webhook", manual: "Run now" }

function RunStatus({ run }: { run: AutomationRun }) {
  const [label, tone] =
    run.status === "ok" && run.outcome ? OUTCOME[run.outcome] : run.status === "ok" && run.task?.running ? ["Working", "text-st-progress"] : STATUS[run.status]
  return <span className={clsx("shrink-0", tone)}>{label}</span>
}

function RunTask({ run }: { run: AutomationRun }) {
  if (!run.task_id) return null
  if (!run.task) return <span className="text-faint">(task deleted)</span>
  const { task_id, task } = run
  return (
    <button type="button" className="min-w-0 truncate text-left text-muted hover:text-fg hover:underline" onClick={() => openTask(task_id)} title={task.title}>
      <span className="font-mono">{task.key}</span> {task.title}
    </button>
  )
}

function RunHistory({ hostId, automation }: { hostId: string; automation: Automation }) {
  const { data, failed } = useAtomValue(automationRunsAtom({ host_id: hostId, automation_id: automation.id }))
  if (failed && !data) return <div className="mt-2 text-xs text-red-400">{failed}</div>
  const runs = data?.runs
  if (!runs) return null
  if (!runs.length) return <div className="mt-2 pl-4 text-[11.5px] text-faint">Nothing yet.</div>
  return (
    <div className="mt-2 max-h-72 space-y-1 overflow-y-auto pl-4" data-testid="automation-runs">
      {runs.map((r) => (
        <div key={r.id} className="text-[11.5px]">
          <div className="flex min-w-0 items-center gap-2">
            <span className="w-16 shrink-0 text-faint" title={localeString(r.created_at)}>
              {timeAgo(r.created_at)}
            </span>
            <span className="w-16 shrink-0 text-faint">{SOURCE_LABEL[r.source]}</span>
            <RunStatus run={r} />
            {r.event && <span className="shrink-0 font-mono text-faint">{r.event}</span>}
            {r.count > 1 && <span className="shrink-0 text-faint">×{r.count}</span>}
            <RunTask run={r} />
            {!!r.cost_usd && <span className="ml-auto shrink-0 text-faint">{usd(r.cost_usd)}</span>}
          </div>
          {r.detail && r.status !== "duplicate" && <div className="pl-[8.5rem] break-words text-faint">{r.detail}</div>}
        </div>
      ))}
    </div>
  )
}

export function ProjectAutomationRow({
  automation: a,
  project,
  ...row
}: { project: Project } & Pick<Parameters<typeof AutomationRow>[0], "automation" | "tz" | "onToggle" | "onEdit" | "onRun" | "onDelete">) {
  const target = useBoard((s) => (a.action.kind === "send_to_task" ? s.tasks[a.action.task_id] : undefined))
  const runsWith = a.action.kind === "create_task" ? [a.action.model, a.action.effort && `${a.action.effort} effort`].filter(Boolean).join(", ") : ""
  const what =
    a.action.kind === "create_task"
      ? `Creates "${a.action.title}"${a.action.start ? " and starts its agent" : ""}${runsWith ? ` (${runsWith})` : ""}`
      : `Messages ${target ? `${project.key}-${target.number} ${target.title}` : "a task"}`
  const last = a.last_run
  return (
    <AutomationRow
      {...row}
      automation={a}
      hostId={project.host_id}
      detail={what}
      webhookRun={{ label: "Test", title: "Send it a test delivery" }}
      lastWord={a.trigger.kind === "webhook" && last?.source === "webhook" ? "delivery" : "run"}
      lastDetail={last?.task && <span className="truncate">{last.task.key}</span>}
      off="Off"
    />
  )
}

export function AutomationRow(p: {
  automation: Automation
  hostId: string
  tz: TimeZone | null
  detail: ReactNode
  aside?: ReactNode | undefined
  webhookRun: { label: string; title: string }
  lastWord?: string | undefined
  lastDetail?: ReactNode | undefined
  off: string
  testId?: string | undefined
  onToggle: (enabled: boolean) => void
  onEdit: () => void
  onRun: () => unknown
  onDelete: () => void
}) {
  const { automation: a } = p
  const [open, setOpen] = useState(false)
  const [running, setRunning] = useState(false)
  const last = a.last_run
  const webhook = a.trigger.kind === "webhook"
  return (
    <div className="px-3 py-2" data-testid={p.testId}>
      <div className="flex items-center gap-3">
        <Toggle checked={a.enabled} onChange={p.onToggle} label="" />
        <button type="button" className="min-w-0 flex-1 text-left" onClick={p.onEdit}>
          <div className={clsx("flex items-center gap-1.5 text-[13px]", !a.enabled && "text-faint")}>
            {webhook ? <Webhook size={13} className="shrink-0 text-muted" /> : <Clock size={13} className="shrink-0 text-muted" />}
            <span className="truncate font-medium">{a.name}</span>
          </div>
          <div className="truncate text-[11.5px] text-faint">
            {triggerText(a.trigger, p.tz)} · {p.detail}
          </div>
        </button>
        {p.aside}
        <Button
          size="sm"
          variant="ghost"
          disabled={running}
          title={webhook ? p.webhookRun.title : "Run it now, whether or not it's on"}
          onClick={() => {
            setRunning(true)
            void Promise.resolve(p.onRun()).finally(() => setRunning(false))
          }}
        >
          <Play size={12} /> {webhook ? p.webhookRun.label : "Run now"}
        </Button>
        <Button size="sm" variant="ghost" onClick={p.onEdit}>
          Edit
        </Button>
        <Button size="sm" variant="ghost" onClick={p.onDelete} title="Delete">
          <Trash2 size={13} />
        </Button>
      </div>
      <button
        type="button"
        onClick={() => setOpen(!open)}
        className="mt-1 flex w-full min-w-0 items-center gap-1.5 text-left text-[11.5px] text-faint hover:text-muted"
      >
        {open ? <ChevronDown size={12} className="shrink-0" /> : <ChevronRight size={12} className="shrink-0" />}
        {last ? (
          <>
            <span className="shrink-0">
              Last {p.lastWord && `${p.lastWord} `}
              {timeAgo(last.created_at)}:
            </span>
            <RunStatus run={last} />
            {p.lastDetail}
          </>
        ) : (
          <span>{webhook ? "No deliveries yet" : "Hasn't run yet"}</span>
        )}
        {a.enabled && a.next_run_at && (
          <span className="ml-auto shrink-0" title={localeString(a.next_run_at)}>
            Next {timeUntil(a.next_run_at)} ({localTime(a.next_run_at)})
          </span>
        )}
        {!a.enabled && <span className="ml-auto shrink-0">{p.off}</span>}
      </button>
      {open && <RunHistory hostId={p.hostId} automation={a} />}
    </div>
  )
}

const PrettyJson = Schema.fromJsonString(Schema.Unknown, { space: 2 })
const pretty = (v: unknown) => Option.getOrElse(Schema.encodeUnknownOption(PrettyJson)(v), () => "{}")
const parse = Schema.decodeUnknownOption(PrettyJson)
const EXAMPLE = { action: "opened", issue: { number: 1, title: "An issue", body: "What it says", labels: [] } }

export function TestDelivery({ hostId, automation, onClose }: { hostId: string; automation: Automation; onClose: () => void }) {
  const latest = useAtomValue(automationRunsAtom({ host_id: hostId, automation_id: automation.id }))
  const loaded = latest.data !== null || latest.failed !== null
  const delivery = latest.data?.latest_delivery ?? null
  const { draft: event, setDraft: setEvent } = useDraft(loaded ? (delivery?.event ?? "issues") : "")
  const { draft: body, setDraft: setBody } = useDraft<string | null>(loaded ? pretty(delivery?.body ?? EXAMPLE) : null)
  const [sending, run] = useMutation("automations.run")
  const [invalid, setErr] = useState<string | null>(null)
  const [result, setResult] = useState<AutomationRun | null>(null)
  const send = () => {
    setErr(null)
    setResult(null)
    const parsed = parse(body ?? "{}")
    if (Option.isNone(parsed)) return setErr("The body isn't valid JSON.")
    void run(hostId, { id: automation.id, payload: parsed.value, event }).then((exit) => Exit.isSuccess(exit) && setResult(exit.value))
  }
  return (
    <Modal title={`Test ${automation.name}`} onClose={onClose} onSubmit={send} width="max-w-2xl">
      <div className="space-y-3">
        <div className="text-[12px] text-faint">
          Runs it now with this delivery, through its filters (but not its secret, duplicate check or coalescing), whether or not it's on. It starts from the
          latest delivery it got.
        </div>
        <Field label="Event (X-GitHub-Event)">
          <Input className="font-mono text-[12px]" value={event} onChange={(e) => setEvent(e.target.value)} placeholder="issues" />
        </Field>
        <Field label="Body">
          <Textarea rows={14} className="font-mono text-[12px]" value={body ?? ""} spellCheck={false} onChange={(e) => setBody(e.target.value)} />
        </Field>
        {result && (
          <div className="flex min-w-0 items-center gap-2 rounded-md border border-line/70 px-3 py-2 text-[12.5px]" data-testid="test-result">
            <RunStatus run={result} />
            <RunTask run={result} />
            {result.detail && <span className="min-w-0 truncate text-faint">{result.detail}</span>}
          </div>
        )}
        <ModalFooter className="space-y-3">
          {(invalid ?? sending.error ?? latest.failed) && <div className="text-xs text-red-400">{invalid ?? sending.error ?? latest.failed}</div>}
          <div className="flex items-center justify-end gap-2">
            <span className="mr-auto text-[11.5px] text-faint">{SUBMIT_KEYS} to send</span>
            <Button variant="ghost" onClick={onClose}>
              Close
            </Button>
            <Button variant="primary" disabled={sending.busy || body === null} onClick={send}>
              <Play size={12} /> Send test delivery
            </Button>
          </div>
        </ModalFooter>
      </div>
    </Modal>
  )
}
