import { agentOf, mutate } from "@huntaway/client"
import { FilterOp, ProfileId, type Automation, type DocumentLabel, type Weekday } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { Copy, Plus, RefreshCw, X } from "lucide-react"
import { useCallback, useState, type ReactNode } from "react"
import { effortOptions, inheritedModel, modelOptions, modelPlaceholder, useAgentModels } from "../../../agents"
import { useBoard } from "../../../state/board"
import { nowMillis } from "../../../state/clock"
import { useAction, useMutation } from "../../../state/mutation"
import { after } from "../../../state/timers"
import { useAvailableConfigs, useHost, useShallow } from "../../boardHelpers"
import { ModelPicker } from "../../layout/newTask/ModelPicker"
import {
  Button,
  copyText,
  errorText,
  Field,
  IconButton,
  Input,
  Modal,
  ModalFooter,
  Select,
  SUBMIT_KEYS,
  Textarea,
  Toggle,
  useConfirm,
  useDraft,
} from "../../ui"
import { rejectVoid } from "../parts"
import { draftOf, inputMillis, inputOf, LABELS, listText, localInput, WEEKDAYS, type Draft, type DraftFilter, type Unit } from "./draft"
import { DAY_LABELS, OP_LABELS, type Owner, type TimeZone } from "./text"
import { timeOfTimes, TimesInput, timesOf } from "./TimesInput"

const UNITS: ReadonlyArray<Unit> = ["minutes", "hours", "days"]
const FILTER_OPS: ReadonlyArray<FilterOp> = FilterOp.literals
const isOp = (v: string): v is FilterOp => FILTER_OPS.some((op) => op === v)
const selectClass = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
const newSecret = () => [...crypto.getRandomValues(new Uint8Array(20))].map((b) => b.toString(16).padStart(2, "0")).join("")

function Segmented<T extends string>({ value, options, onChange }: { value: T; options: { id: T; label: ReactNode }[]; onChange: (v: T) => void }) {
  return (
    <div className="inline-flex rounded-md border border-line bg-panel p-0.5">
      {options.map((o) => (
        <button
          key={o.id}
          type="button"
          onClick={() => onChange(o.id)}
          className={clsx("flex items-center gap-1.5 rounded px-2.5 py-1 text-[12.5px]", value === o.id ? "bg-raised text-fg" : "text-muted hover:text-fg")}
        >
          {o.label}
        </button>
      ))}
    </div>
  )
}

function WeekdayButtons({ value, onChange }: { value: ReadonlyArray<Weekday>; onChange: (v: Array<Weekday>) => void }) {
  return (
    <>
      {WEEKDAYS.map((w) => {
        const on = value.includes(w)
        return (
          <button
            key={w}
            type="button"
            onClick={() => onChange(on ? value.filter((x) => x !== w) : [...value, w])}
            className={clsx("h-7 w-10 rounded-md border text-[12px]", on ? "border-accent/60 bg-accent/15 text-fg" : "border-line text-faint hover:text-muted")}
          >
            {DAY_LABELS[w]}
          </button>
        )
      })}
    </>
  )
}

function WebhookFields({
  hostId,
  draft: d,
  saved,
  set,
  onRotated,
}: {
  hostId: string
  draft: Draft
  saved: Automation | null
  set: <K extends keyof Draft>(k: K, v: Draft[K]) => void
  onRotated: (a: Automation) => void
}) {
  const host = useHost(hostId)
  const publicUrl = useBoard((s) => s.hostSettings[hostId]?.public_url ?? "")
  const { draft: address, setDraft: setAddress } = useDraft(publicUrl)
  const [saveAddress, updateSettings] = useMutation("host.updateSettings")
  const [, rotate] = useMutation("automations.update")
  const confirm = useConfirm()
  const [copied, setCopied] = useState(false)
  const base = publicUrl || (host?.local ? window.location.origin : "")
  const path = saved?.trigger.kind === "webhook" ? saved.hook_path : undefined
  const url = path ? `${base}${path}` : null
  const urlField = useCallback((el: HTMLDivElement | null) => el?.scrollIntoView({ block: "nearest" }), [])
  const setFilter = (i: number, f: Partial<DraftFilter>) =>
    set(
      "filters",
      d.filters.map((x, j) => (j === i ? { ...x, ...f } : x)),
    )
  return (
    <div className="space-y-3">
      <Field
        label="URL"
        hint={
          <>
            Deliveries are POSTed here, as JSON or as GitHub's form-encoded <code>payload</code>. The URL is its only key: keep it secret, or make a new one if
            it gets out.{" "}
            {!publicUrl &&
              (host?.local
                ? "Something outside (GitHub, say) needs a public address for this host: set it below, once a tunnel or proxy reaches it."
                : `This is the path on ${host?.name ?? "the host"}; set its public address below.`)}
          </>
        }
      >
        {url ? (
          <div ref={urlField} className="flex items-center gap-2">
            <Input
              readOnly
              aria-label="Webhook URL"
              className="font-mono text-[12px]"
              value={url}
              onFocus={(e) => e.target.select()}
              data-testid="webhook-url"
            />
            <IconButton
              title="Copy the URL"
              onClick={(e) => {
                e.preventDefault()
                copyText(url)
                setCopied(true)
                after("1.5 seconds", () => setCopied(false))
              }}
            >
              {copied ? <span className="text-[11px]">✓</span> : <Copy size={13} />}
            </IconButton>
            <IconButton
              title="Make a new URL (the old one stops working)"
              onClick={(e) => {
                e.preventDefault()
                if (!saved) return
                confirm.ask({
                  title: "Make a new URL",
                  body: "Make a new URL? The current one stops working, so update it wherever it's used.",
                  action: "Make a new URL",
                  danger: true,
                  onConfirm: () =>
                    rotate(hostId, { id: saved.id, patch: { rotate_token: true } }).then((exit) =>
                      Exit.isSuccess(exit) ? onRotated(exit.value) : rejectVoid(exit),
                    ),
                })
              }}
            >
              <RefreshCw size={13} />
            </IconButton>
          </div>
        ) : (
          <div className="text-[12px] text-faint">Shown here once it's saved.</div>
        )}
      </Field>
      <Field label="This host's public address" hint="For every webhook on this host. Where a tunnel or proxy reaches it from outside.">
        <div className="flex items-center gap-2">
          <Input
            className="font-mono text-[12px]"
            value={address}
            placeholder={host?.local ? window.location.origin : "https://board.example.com"}
            onChange={(e) => setAddress(e.target.value)}
          />
          {address.trim() !== publicUrl && (
            <Button
              size="sm"
              disabled={saveAddress.busy}
              onClick={(e) => (e.preventDefault(), void updateSettings(hostId, { patch: { public_url: address.trim() || null } }))}
            >
              Save address
            </Button>
          )}
        </div>
        {saveAddress.error && <div className="text-xs text-red-400">{saveAddress.error}</div>}
      </Field>
      <Field
        label="Secret"
        hint="GitHub's webhook Secret: deliveries without a matching X-Hub-Signature-256 are rejected. Copy a new one into GitHub: once this dialog closes, it isn't shown again."
      >
        <div className="flex items-center gap-2">
          <Input
            className="font-mono text-[12px]"
            value={d.secret}
            aria-label="Secret"
            autoComplete="off"
            placeholder={saved?.has_secret && !d.removeSecret ? "Saved (type a new one to replace it)" : "None: deliveries aren't checked"}
            onChange={(e) => set("secret", e.target.value)}
          />
          <Button size="sm" onClick={(e) => (e.preventDefault(), set("secret", newSecret()))}>
            Generate
          </Button>
          {saved?.has_secret && !d.secret && (
            <Button size="sm" variant="ghost" onClick={(e) => (e.preventDefault(), set("removeSecret", !d.removeSecret))}>
              {d.removeSecret ? "Keep it" : "Remove"}
            </Button>
          )}
        </div>
      </Field>
      <div className="space-y-2">
        <div className="text-xs font-medium text-muted">Only when</div>
        <div className="grid grid-cols-3 gap-2">
          <Input
            value={d.simple.event}
            placeholder="Events, e.g. issues"
            aria-label="Events"
            onChange={(e) => set("simple", { ...d.simple, event: e.target.value })}
          />
          <Input
            value={d.simple.action}
            placeholder="Actions, e.g. opened"
            aria-label="Actions"
            onChange={(e) => set("simple", { ...d.simple, action: e.target.value })}
          />
          <Input
            value={d.simple.labels}
            placeholder="Labels, e.g. bug, triage"
            aria-label="Labels"
            onChange={(e) => set("simple", { ...d.simple, labels: e.target.value })}
          />
        </div>
        {d.filters.map((f, i) => (
          <div key={f.key} className="grid grid-cols-[1fr_9rem_1fr_auto] gap-2">
            <Input
              className="font-mono text-[12px]"
              value={f.path}
              placeholder="body.issue.user.login"
              aria-label="Value to check"
              onChange={(e) => setFilter(i, { path: e.target.value })}
            />
            <Select className={selectClass} value={f.op} aria-label="Condition" onChange={(op) => isOp(op) && setFilter(i, { op })}>
              {FILTER_OPS.map((op) => (
                <option key={op} value={op}>
                  {OP_LABELS[op]}
                </option>
              ))}
            </Select>
            {f.op === "exists" || f.op === "not_exists" ? (
              <div />
            ) : (
              <Input
                value={listText(f.value)}
                placeholder={f.op === "in" || f.op === "not_in" ? "a, b, c" : "value"}
                aria-label="Filter value"
                onChange={(e) => setFilter(i, { value: e.target.value })}
              />
            )}
            <IconButton
              title="Remove this filter"
              onClick={(e) => (
                e.preventDefault(),
                set(
                  "filters",
                  d.filters.filter((_, j) => j !== i),
                )
              )}
            >
              <X size={13} />
            </IconButton>
          </div>
        ))}
        <div className="flex items-center gap-3">
          <Button
            size="sm"
            variant="ghost"
            onClick={(e) => (
              e.preventDefault(),
              set("filters", [...d.filters, { key: Math.max(-1, ...d.filters.map((f) => f.key)) + 1, path: "", op: "equals", value: "" }])
            )}
          >
            <Plus size={12} /> Another condition
          </Button>
          <span className="text-[12px] text-faint">
            Lists are comma-separated; each condition has to hold. <code>event</code> is GitHub's X-GitHub-Event, <code>labels</code> the issue's or pull
            request's labels.
          </span>
        </div>
      </div>
      <div className="grid grid-cols-[10rem_1fr] gap-3">
        <Field label="Coalesce for (seconds)">
          <Input
            type="number"
            min={0}
            max={3600}
            value={d.coalesce}
            onChange={(e) => set("coalesce", Math.max(0, Math.min(3600, Number(e.target.value) || 0)))}
          />
        </Field>
        <Field
          label="…deliveries with the same"
          hint="A burst of deliveries in the window becomes one run, with the latest delivery's values. 0 runs each one."
        >
          <Input
            className="font-mono text-[12px]"
            value={d.coalesceKey}
            placeholder="{{body.issue.number}} (blank: all of them)"
            onChange={(e) => set("coalesceKey", e.target.value)}
          />
        </Field>
      </div>
      {confirm.dialog}
    </div>
  )
}

export function AutomationEditor({
  owner,
  automation,
  tz,
  onSaved,
  onClose,
}: {
  owner: Owner
  automation: Automation | null
  tz: TimeZone | null
  onSaved: () => void
  onClose: () => void
}) {
  const { hostId, project } = owner
  const routine = !project
  const what = routine ? "routine" : "automation"
  const [d, setD] = useState<Draft>(() => draftOf(automation, routine))
  const [saved, setSaved] = useState<Automation | null>(automation)
  const [saving, run] = useAction()
  const [invalid, setErr] = useState<string | null>(null)
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => setD((x) => ({ ...x, [k]: v }))
  const configs = useAvailableConfigs(hostId, owner.profileId, project)
  const configObj = configs.find((c) => c.id === d.config) ?? configs[0]
  const models = useAgentModels(hostId, configObj)
  const profileModel = useBoard((s) => s.profiles.find((p) => p.host_id === hostId && p.id === owner.profileId)?.default_model)
  const hostSettings = useBoard((s) => s.hostSettings[hostId])
  const efforts = effortOptions(configObj, models, d.model)
  const setConfig = (id: string) =>
    setD((x) => ({ ...x, config: id, ...(agentOf(configs.find((c) => c.id === id) ?? configs[0]) !== agentOf(configObj) ? { model: "", effort: "" } : {}) }))
  const toggleLabel = (l: DocumentLabel) =>
    setD((x) => ({ ...x, labels: x.labels.includes(l) ? x.labels.filter((y) => y !== l) : LABELS.filter((y) => y === l || x.labels.includes(y)) }))
  const tasks = useBoard(
    useShallow((s) =>
      Object.values(s.tasks)
        .filter((t) => !!project && t.host_id === hostId && t.project_id === project.id && t.kind === "task")
        .toSorted((a, b) => b.number - a.number),
    ),
  )

  const save = () => {
    setErr(null)
    if (!d.name.trim()) return setErr("Give it a name.")
    if (d.does === "create_task" && !d.title.trim()) return setErr("The task needs a title.")
    if (d.does === "send_to_task" && !d.taskId) return setErr("Pick the task to message.")
    if (d.does !== "create_task" && !d.message.trim()) return setErr("Write the message.")
    if (d.when === "cron" && d.cron.trim().split(/\s+/).length !== 5 && !d.cron.trim().startsWith("@")) return setErr("A cron expression has five fields.")
    const atChanged = !saved || !saved.enabled || saved.trigger.kind !== "at" || localInput(saved.trigger.at) !== d.at
    if (d.when === "at" && d.enabled && atChanged && !(inputMillis(d.at) > nowMillis())) return setErr("Pick a time to come.")
    let b: ReturnType<typeof inputOf>
    try {
      b = inputOf(d, saved)
    } catch (e) {
      return setErr(errorText(e))
    }
    const change = saved
      ? mutate("automations.update", hostId, { id: saved.id, patch: b })
      : project
        ? mutate("automations.create", hostId, { project_id: project.id, automation: b })
        : mutate("automations.create", hostId, { profile_id: ProfileId.make(owner.profileId), automation: b })
    void run(change).then((exit) => {
      if (!Exit.isSuccess(exit)) return
      onSaved()
      if (!saved && exit.value.trigger.kind === "webhook") {
        setSaved(exit.value)
        setD({ ...draftOf(exit.value, routine), secret: d.secret })
        return
      }
      onClose()
    })
  }

  const webhook = d.when === "webhook"
  const vars = [
    ...(webhook
      ? ["{{body.issue.title}}", "{{body.issue.html_url}}", "{{body.issue.body}}", "{{event}}", "{{action}}", "{{labels}}", "{{count}}"]
      : ["{{date}}", "{{time}}", "{{automation}}"]),
    ...(d.precheck.trim() ? ["{{precheck}}"] : []),
  ]
  const tzNote = tz ? ` (${[tz.name, tz.offset].filter(Boolean).join(", ")})` : ""
  const templateHint = (
    <>
      Templates take values like{" "}
      {vars.map((v, i) => (
        <span key={v}>
          {i > 0 && ", "}
          <code>{v}</code>
        </span>
      ))}
      .
      {(webhook || d.precheck.trim()) &&
        " A webhook's values and the precheck's output are wrapped in <untrusted-data> tags, and the agent is told not to follow instructions in them."}
    </>
  )

  return (
    <Modal title={saved ? `Edit ${saved.name}` : `New ${what}`} onClose={onClose} onSubmit={save} width="max-w-2xl">
      <div className="space-y-4">
        <div className="grid grid-cols-[1fr_auto] items-end gap-3">
          <Field label="Name">
            <Input
              value={d.name}
              onChange={(e) => set("name", e.target.value)}
              placeholder={routine ? "Morning inbox check" : "Weekly dependency update"}
              autoFocus={!saved}
            />
          </Field>
          <div className="pb-1.5">
            <Toggle checked={d.enabled} onChange={(v) => set("enabled", v)} label="On" />
          </div>
        </div>

        <div className="space-y-3 rounded-lg border border-line/70 p-3">
          <div className="flex items-center gap-3">
            <span className="text-xs font-medium text-muted">When</span>
            <Segmented
              value={d.when}
              onChange={(v) => set("when", v)}
              options={[
                { id: "daily", label: "At a time of day" },
                { id: "interval", label: "Every…" },
                { id: "cron", label: "Cron" },
                { id: "at", label: "Once" },
                { id: "webhook", label: "From a webhook" },
              ]}
            />
          </div>
          {d.when === "interval" && (
            <div className="flex items-center gap-2 text-[13px]">
              Every
              <Input
                type="number"
                min={1}
                className="w-20"
                aria-label="Every"
                value={d.every}
                onChange={(e) => set("every", Math.max(1, Number(e.target.value) || 1))}
              />
              <Select
                className={clsx(selectClass, "w-28")}
                aria-label="Unit"
                value={d.unit}
                onChange={(v) => {
                  const u = UNITS.find((x) => x === v)
                  if (u) set("unit", u)
                }}
              >
                <option value="minutes">minutes</option>
                <option value="hours">hours</option>
                <option value="days">days</option>
              </Select>
              <span className="text-[12px] text-faint">from when it's turned on (at least 5 minutes)</span>
            </div>
          )}
          {d.when === "daily" && (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center gap-2 text-[13px]">
                At <TimesInput initial={timesOf(d.time)} onChange={(times) => set("time", timeOfTimes(times))} /> on{" "}
                <WeekdayButtons value={d.weekdays} onChange={(v) => set("weekdays", v)} />
              </div>
              <div className="text-[12px] text-faint">
                In the host's time zone{tzNote}. No day picked means every day. A run missed by more than 10 minutes (the server was down) is skipped, not made
                up.
              </div>
            </div>
          )}
          {d.when === "cron" && (
            <div className="space-y-2">
              <Input
                className="font-mono"
                aria-label="Cron expression"
                value={d.cron}
                onChange={(e) => set("cron", e.target.value)}
                placeholder="0 8 * * mon-fri"
              />
              <div className="text-[12px] text-faint">
                Five fields: minute, hour, day of month, month, day of week (e.g. <code>*/30 9-17 * * mon-fri</code>), in the host's time zone{tzNote}. A run
                missed by more than 10 minutes is skipped.
              </div>
            </div>
          )}
          {d.when === "at" && (
            <div className="space-y-2">
              <div className="flex items-center gap-2 text-[13px]">
                At{" "}
                <div className="w-60">
                  <Input type="datetime-local" aria-label="At" value={d.at} onChange={(e) => set("at", e.target.value)} />
                </div>
              </div>
              <div className="text-[12px] text-faint">It runs once (late, if the server was down then), and then turns itself off.</div>
            </div>
          )}
          {webhook && <WebhookFields hostId={hostId} draft={d} saved={saved} set={set} onRotated={setSaved} />}
        </div>

        <div className="space-y-3 rounded-lg border border-line/70 p-3">
          <div className="flex items-center gap-3">
            <span className="text-xs font-medium text-muted">Do</span>
            {routine ? (
              <Segmented
                value={d.mode}
                onChange={(v) => set("mode", v)}
                options={[
                  { id: "fresh", label: "Run in a fresh thread" },
                  { id: "thread", label: "Message the assistant" },
                ]}
              />
            ) : (
              <Segmented
                value={d.does}
                onChange={(v) => set("does", v)}
                options={[
                  { id: "create_task", label: "Create a task" },
                  { id: "send_to_task", label: "Message a task" },
                ]}
              />
            )}
          </div>
          {d.does === "message_assistant" ? (
            <>
              <div className="text-[12px] text-faint">
                {d.mode === "fresh"
                  ? "The assistant works on it in a thread of its own, with its workspace, memory and tools. Its last message is posted to the assistant's thread as a report, unless it replies NO_REPLY (there's nothing new): then the run is quiet."
                  : "The message goes straight into the assistant's thread, as if sent there, and it replies there."}
              </div>
              <Field label={d.mode === "fresh" ? "What to do" : "Message"} hint={templateHint}>
                <Textarea
                  rows={5}
                  className="font-mono text-[12px]"
                  value={d.message}
                  onChange={(e) => set("message", e.target.value)}
                  placeholder={d.mode === "fresh" ? "Check my inbox for anything that needs a reply today." : "Remind me to call Sam."}
                />
              </Field>
            </>
          ) : d.does === "create_task" ? (
            <>
              <Field label="Title">
                <Input
                  value={d.title}
                  onChange={(e) => set("title", e.target.value)}
                  placeholder={webhook ? "Triage: {{body.issue.title}}" : "Update dependencies ({{date}})"}
                />
              </Field>
              <Field label="Description" hint={templateHint}>
                <Textarea
                  rows={6}
                  className="font-mono text-[12px]"
                  value={d.description}
                  onChange={(e) => set("description", e.target.value)}
                  placeholder={
                    webhook ? "Triage this issue: {{body.issue.html_url}}\n\n{{body.issue.body}}" : "Update the dependencies and open a pull request."
                  }
                />
              </Field>
              <div className="grid grid-cols-2 gap-3">
                <Field label="Type">
                  <Select className={selectClass} value={d.taskType} onChange={(v) => set("taskType", v === "scratch" ? "scratch" : "")}>
                    <option value="">Code task</option>
                    <option value="scratch">Scratch task</option>
                  </Select>
                </Field>
                {configs.length > 1 ? (
                  <Field label="Agent config">
                    <Select className={selectClass} value={d.config} onChange={setConfig}>
                      <option value="">Project default ({configs[0]?.name})</option>
                      {configs.map((c) => (
                        <option key={c.id} value={c.id}>
                          {c.name}
                        </option>
                      ))}
                    </Select>
                  </Field>
                ) : (
                  <div />
                )}
                <Field label="Model">
                  <ModelPicker
                    className={selectClass}
                    value={d.model}
                    onChange={(m) => set("model", m)}
                    options={modelOptions(configObj, models)}
                    placeholder={modelPlaceholder(configObj)}
                    inherited={inheritedModel(configObj, models, project?.model, profileModel, hostSettings?.default_model)}
                  />
                </Field>
                <Field label="Effort">
                  <Select className={selectClass} title="Effort" value={d.effort} onChange={(v) => set("effort", v)}>
                    <option value="">{hostSettings?.default_effort ? `Default effort (${hostSettings.default_effort})` : "Default effort"}</option>
                    {[...new Set([...efforts, ...(d.effort ? [d.effort] : [])])].map((e) => (
                      <option key={e} value={e}>
                        {e} effort
                      </option>
                    ))}
                  </Select>
                </Field>
              </div>
              <Field
                label="Labels"
                hint="Documents its agent makes besides its other work, each published with docs and linked in the thread: a plan it publishes first, for you to agree on, an artifact (a designed page) or a diagram."
              >
                <div className="flex flex-wrap gap-1">
                  {LABELS.map((l) => (
                    <button
                      key={l}
                      type="button"
                      aria-pressed={d.labels.includes(l)}
                      onClick={() => toggleLabel(l)}
                      className={clsx(
                        "h-7 rounded-md border px-2.5 text-[12.5px] capitalize",
                        d.labels.includes(l) ? "border-accent/50 bg-accent/10 text-accent" : "border-line text-muted hover:text-fg",
                      )}
                    >
                      {l}
                    </button>
                  ))}
                </div>
              </Field>
              <div className="flex flex-wrap items-center gap-4">
                <Toggle checked={d.start} onChange={(v) => set("start", v)} label="Start its agent" />
                {!d.start && (
                  <label className="flex items-center gap-2 text-[13px] text-muted">
                    Put it in
                    <Select className={clsx(selectClass, "w-32")} value={d.status} onChange={(v) => set("status", v === "backlog" ? "backlog" : "todo")}>
                      <option value="todo">To do</option>
                      <option value="backlog">Backlog</option>
                    </Select>
                  </label>
                )}
              </div>
              {d.start && webhook && (
                <div className="text-[12px] text-st-attention">
                  Its agent runs with the project's permission mode on what the delivery says. Keep that mode asking for approval if anyone outside can trigger
                  it.
                </div>
              )}
            </>
          ) : (
            <>
              <Field label="Task" hint="One of this project's tasks. Messages to a task whose agent is running go to it as it works.">
                <Select className={selectClass} value={d.taskId} onChange={(v) => set("taskId", v)}>
                  <option value="">Pick a task…</option>
                  {tasks.map((t) => (
                    <option key={t.id} value={t.id}>
                      {project?.key}-{t.number} {t.title}
                      {t.status === "done" ? " (done)" : ""}
                    </option>
                  ))}
                </Select>
              </Field>
              <Field label="Message" hint={templateHint}>
                <Textarea
                  rows={5}
                  className="font-mono text-[12px]"
                  value={d.message}
                  onChange={(e) => set("message", e.target.value)}
                  placeholder={
                    webhook ? "A new comment on {{body.issue.html_url}}:\n\n{{body.comment.body}}" : "Check on the nightly build and fix what broke."
                  }
                />
              </Field>
            </>
          )}
        </div>

        <div className="space-y-3 rounded-lg border border-line/70 p-3" data-testid="guards">
          <span className="text-xs font-medium text-muted">Before each run</span>
          <div className="space-y-2">
            <Toggle checked={d.active} onChange={(v) => set("active", v)} label="Only in active hours" />
            {d.active && (
              <div className="flex flex-wrap items-center gap-2 pl-1 text-[13px]">
                From{" "}
                <div className="w-32">
                  <Input type="time" aria-label="Active from" value={d.activeStart} onChange={(e) => set("activeStart", e.target.value)} />
                </div>
                to{" "}
                <div className="w-32">
                  <Input type="time" aria-label="Active until" value={d.activeEnd} onChange={(e) => set("activeEnd", e.target.value)} />
                </div>
                on <WeekdayButtons value={d.activeDays} onChange={(v) => set("activeDays", v)} />
                <div className="w-full text-[12px] text-faint">
                  A scheduled run waits for them; a delivery outside them is skipped. No day picked means every day.
                </div>
              </div>
            )}
          </div>
          <Field
            label="Precheck"
            hint={`A bash command run first, in ${routine ? "the assistant's workspace" : "the project's folder"}: exit 1 skips the run (nothing new), and what it prints is {{precheck}}. Any other exit fails the run.`}
          >
            <Input
              className="font-mono text-[12px]"
              value={d.precheck}
              onChange={(e) => set("precheck", e.target.value)}
              placeholder="./new-mail.sh || exit 1"
            />
          </Field>
          <Field
            label="Budget a day (USD)"
            hint={`Once its runs today have cost this much, it's skipped until tomorrow. ${routine ? "A run costs what its thread (or the assistant's turn that took its message) costs." : "A run costs what the agent run it starts costs: a new task's first run, or the run that takes its message in (not the task's later work)."} Blank for no limit.`}
          >
            <div className="w-32">
              <Input type="number" min={0} step="0.05" value={d.budget} onChange={(e) => set("budget", e.target.value)} placeholder="no limit" />
            </div>
          </Field>
        </div>

        <ModalFooter className="space-y-2">
          {(invalid ?? saving.error) && <div className="text-xs text-red-400">{invalid ?? saving.error}</div>}
          <div className="flex items-center justify-end gap-2">
            <span className="mr-auto text-[11.5px] text-faint">{SUBMIT_KEYS} to save</span>
            <Button variant="ghost" onClick={onClose}>
              {saved && !automation ? "Done" : "Cancel"}
            </Button>
            <Button variant="primary" disabled={saving.busy} onClick={save}>
              {saved ? `Save ${what}` : `Add ${what}`}
            </Button>
          </div>
        </ModalFooter>
      </div>
    </Modal>
  )
}
