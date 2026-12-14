import { hostStatuses, LABELS, type HostAgentConfig as ClaudeConfig, type HostProject as Project } from "@huntaway/client"
import {
  AgentConfigId,
  COLUMN_ROUNDS,
  isDataNode,
  Status,
  WORKFLOW_MAX_WEIGHT,
  WORKFLOW_PATHS,
  WorkflowCheck,
  workflowDataInputs,
  workflowWaits,
  workflowWire,
  type WorkflowGraph,
  type WorkflowNode,
} from "@huntaway/contracts"
import { clsx } from "clsx"
import { Schema } from "effect"
import { Flag, Plus, Trash2, Unplug } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useAvailableConfigs } from "../../boardHelpers"
import { ReviewerRow } from "../../task/Reviewers"
import { Button, Field, Input, Select, Toggle } from "../../ui"
import { AgentStepTools } from "../AgentStepTools"
import { TemplateField } from "../TemplateField"
import { doneNote, mergeNote, type NodePatch } from "./graph"
import { CHECK_LABELS, dataLabel, KIND_STYLE, kindTitle, nodeTitle, pathShare } from "./text"

const selectClass = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
const TEMPLATES =
  "{{task.key}}, {{task.title}}, {{task.description}}, {{branch}}, {{commit}}, {{workflow}}, {{issues}}, and {{<step id>.text}} or {{<step id>.issues}}"
const isStatus = Schema.is(Status)
const isCheck = Schema.is(WorkflowCheck)
const FIRST_LABEL = LABELS[0] ?? "plan"
const PROMPTS = ["start", "review", "merge"] as const
const isPrompt = (v: string): v is (typeof PROMPTS)[number] => PROMPTS.some((p) => p === v)
const clampInt = (v: string, max: number) => Math.max(1, Math.min(max, Math.floor(Number(v) || 1)))

function Wired(p: { graph: WorkflowGraph; node: WorkflowNode; input: string; onUnwire: (input: string) => void; children: ReactNode }) {
  const w = workflowWire(p.graph, p.node.id, p.input)
  if (!w) return <>{p.children}</>
  const from = p.graph.nodes.find((x) => x.id === w.from)
  return (
    <div
      className="flex items-center gap-2 rounded border border-amber-400/40 bg-amber-400/5 px-2 py-1.5 text-[12px] text-muted"
      data-testid={`wired-${p.input}`}
    >
      <span className="h-2 w-2 shrink-0 rotate-45 bg-amber-400" />
      <span className="min-w-0 flex-1 truncate">
        From <b>{from ? nodeTitle(from) : w.from}</b> · {dataLabel(w.port)}
      </span>
      <Button size="sm" variant="ghost" title="Unwire it, to use its own text" onClick={() => p.onUnwire(p.input)}>
        <Unplug size={12} />
      </Button>
    </div>
  )
}

function CheckFields(p: {
  label: string
  checks: ReadonlyArray<WorkflowCheck>
  node: Extract<WorkflowNode, { readonly kind: "condition" | "switch" }>
  onChange: (patch: NodePatch) => void
}) {
  const { node: n, onChange } = p
  return (
    <>
      <Field label={p.label}>
        <Select
          className={selectClass}
          value={n.check}
          onChange={(check) => isCheck(check) && onChange({ check, value: check === "task_type" ? "code" : check === "label" ? FIRST_LABEL : undefined })}
        >
          {p.checks.map((c) => (
            <option key={c} value={c}>
              {CHECK_LABELS[c]}
            </option>
          ))}
        </Select>
      </Field>
      {n.check === "task_type" && (
        <Field label="Type">
          <Select className={selectClass} value={n.value ?? "code"} onChange={(value) => onChange({ value })}>
            <option value="code">Code</option>
            <option value="scratch">Scratch</option>
          </Select>
        </Field>
      )}
      {n.check === "label" && (
        <Field label="Label">
          <Select className={selectClass} value={n.value ?? FIRST_LABEL} onChange={(value) => onChange({ value })}>
            {LABELS.map((l) => (
              <option key={l} value={l}>
                {l}
              </option>
            ))}
          </Select>
        </Field>
      )}
    </>
  )
}

function ColumnFields(p: {
  project: Project
  node: Extract<WorkflowNode, { readonly kind: "column" }>
  graph: WorkflowGraph
  statuses: ReadonlyArray<{ readonly id: Status; readonly label: string }>
  onChange: (patch: NodePatch) => void
  onUnwire: (input: string) => void
}) {
  const { project, node: n, graph, onChange, onUnwire } = p
  const taken = new Set(graph.nodes.flatMap((x) => (x.kind === "column" && x.id !== n.id ? [x.status] : [])))
  const promptless = n.status === "needs_attention" || n.status === "done"
  const merge = n.status === "ready_for_merge"
  const note = merge ? mergeNote(graph, n.id) : doneNote(graph, n.id)
  const waits = workflowWaits(n, graph)
  const placed = graph.edges.some((e) => e.input !== undefined && e.from === n.id && e.port === "next")
  const wired = graph.edges.find((e) => e.input === "prompt" && e.to === n.id)
  const own = n.prompt.trim()
  const inherited = n.status === "in_progress" ? project.start_prompt?.trim() : merge ? project.merge_prompt?.trim() : ""
  const sent = wired ? null : own || inherited || ""
  const boardDefault = !wired && !sent && (n.status === "in_progress" || merge)
  return (
    <>
      <Field label="Column" hint="A workflow has one step for each column.">
        <Select
          className={selectClass}
          value={n.status}
          onChange={(status) => {
            if (!isStatus(status)) return
            const none = status === "needs_attention" || status === "done"
            onChange({ status, ...(none ? { prompt: "" } : {}), ...(none || status === "ready_for_merge" ? { done_when: undefined } : {}) })
          }}
        >
          {p.statuses.map((st) => (
            <option key={st.id} value={st.id} disabled={taken.has(st.id)}>
              {st.label}
            </option>
          ))}
        </Select>
      </Field>
      {!promptless && (
        <Field
          label={n.status === "in_progress" ? "Start prompt" : merge ? "How to merge" : "Prompt"}
          hint={
            n.status === "in_progress"
              ? "What the task's agent starts with, after the task's title and description. Blank is the project's start prompt."
              : merge
                ? "The agent's merge instructions, in place of the project's. Blank is the project's."
                : "Sent to the task's agent when the task enters the column. Blank sends nothing, and what comes after runs at once."
          }
        >
          <Wired graph={graph} node={n} input="prompt" onUnwire={onUnwire}>
            <TemplateField graph={graph} self={n.id} rows={5} className="text-[12.5px]" value={n.prompt} onChange={(prompt) => onChange({ prompt })} />
          </Wired>
        </Field>
      )}
      {waits && !merge && (
        <Field label="Done when">
          <Select className={selectClass} value={n.done_when ?? "run_end"} onChange={(v) => onChange({ done_when: v === "finish" ? "finish" : undefined })}>
            <option value="run_end">The agent's turn ends (not asking you anything)</option>
            <option value="finish">The agent says so, with finish_work</option>
          </Select>
        </Field>
      )}
      {n.status === "in_progress" && graph.edges.some((e) => e.input === undefined && e.to === n.id) && (
        <Field
          label="Rounds"
          hint={`A line back into In progress gives the agent its work again. How many times in a row it can before the task moves to Needs attention instead (${COLUMN_ROUNDS} when blank).`}
        >
          <div className="w-24">
            <Input
              type="number"
              min={1}
              max={20}
              placeholder={String(COLUMN_ROUNDS)}
              value={n.max_rounds ?? ""}
              onChange={(e) => onChange({ max_rounds: e.target.value === "" ? undefined : clampInt(e.target.value, 20) })}
            />
          </div>
        </Field>
      )}
      {!waits && placed && note && (
        <div className="space-y-1">
          <span className="block text-xs font-medium text-muted">What happens next, as its value gives it</span>
          <p className="rounded border border-line/70 bg-raised/40 p-2 text-[11.5px] whitespace-pre-wrap text-muted" data-testid="column-next-value">
            {note}
          </p>
        </div>
      )}
      {waits && (wired || sent || note || boardDefault) && (
        <div className="space-y-1" data-testid="column-prompt-preview">
          <span className="block text-xs font-medium text-muted">What the agent is sent</span>
          <div className="space-y-2 rounded border border-line/70 bg-raised/40 p-2 text-[11.5px] whitespace-pre-wrap text-muted">
            {merge && <p className="text-faint">The board's merge message first: which branch to merge into which, and that the task is merged.</p>}
            {wired ? (
              <p className="text-faint italic">The value wired into its prompt.</p>
            ) : sent ? (
              <p>
                {!own && <span className="block text-faint">{merge ? "The project's merge prompt:" : "The project's start prompt:"}</span>}
                {sent}
              </p>
            ) : boardDefault ? (
              <p className="text-faint italic">{merge ? "The board's default merge prompt." : "The board's default start prompt."}</p>
            ) : null}
            {merge && (
              <p className="text-faint">
                {note
                  ? "Then what to do if it can't merge, and how to say it's merged:"
                  : "Then what to do if it can't merge, and to set the task to Done once it is."}
              </p>
            )}
            {note && (
              <p data-testid="column-done-note">
                {placed && <span className="block text-faint">What happens next, where it's wired:</span>}
                {note}
              </p>
            )}
          </div>
        </div>
      )}
      <p className="text-[11.5px] text-faint">
        {merge
          ? note
            ? "Its done comes once the agent says the task is merged (with finish_work), and the line into Done moves it there."
            : "Its done comes once the task is merged: its agent sets it done. A line from its done into Done (directly, or after steps) has the workflow move it there instead, once the agent says it's merged."
          : waits
            ? n.done_when === "finish"
              ? "Its done comes once the agent calls finish_work and ends its turn: a turn that ends without it, or with a question for you, leaves the task in Needs attention until the agent is done. Meanwhile the task stays in In progress rather than going to In review."
              : "Its done comes once the agent's turn ends: one that asks you something leaves the task in Needs attention until the agent is done. Meanwhile the task stays in In progress rather than going to In review: with nothing after done, it goes there then."
            : "Its done comes as soon as a task moves here."}{" "}
        A line into it moves the task here.
      </p>
    </>
  )
}

function ValueFields(p: { node: WorkflowNode; graph: WorkflowGraph; onChange: (patch: NodePatch) => void; onUnwire: (input: string) => void }) {
  const { node: n, graph, onChange, onUnwire } = p
  const inputs = workflowDataInputs(n)
  const uses = graph.edges.filter((e) => e.input !== undefined && e.from === n.id).length
  return (
    <>
      <Field label="Name" hint="What the canvas and the wires from it call it.">
        <Input
          className="h-7"
          value={n.label ?? ""}
          maxLength={60}
          placeholder={kindTitle(n)}
          onChange={(e) => onChange({ label: e.target.value || undefined })}
        />
      </Field>
      {n.kind === "text" && (
        <Field
          label="Text"
          hint={
            <>
              Templates: <code className="text-[11px]">{TEMPLATES}</code>.
            </>
          }
        >
          <TemplateField graph={graph} self={n.id} rows={6} className="text-[12.5px]" value={n.text} onChange={(text) => onChange({ text })} />
        </Field>
      )}
      {n.kind === "task" && <p className="text-[11.5px] text-faint">The task's title, description, key, branch, commit, pull request and labels, as values.</p>}
      {n.kind === "project_prompt" && (
        <Field label="Prompt" hint="The project's own, from its Prompts settings, or the board's if it has none.">
          <Select className={selectClass} value={n.which} onChange={(v) => isPrompt(v) && onChange({ which: v })}>
            <option value="start">Starting a task</option>
            <option value="review">Reviewing its changes</option>
            <option value="merge">Merging it</option>
          </Select>
        </Field>
      )}
      {n.kind === "compose" && (
        <Field
          label="Template"
          hint={
            <>
              Each <code className="text-[11px]">{"{{name}}"}</code> without a dot is an input to wire a value into; unwired, it's the template's own value
              (such as <code className="text-[11px]">{"{{issues}}"}</code>) or left as it is. Templates: <code className="text-[11px]">{TEMPLATES}</code>.
            </>
          }
        >
          <TemplateField
            graph={graph}
            self={n.id}
            rows={6}
            className="font-mono text-[12px]"
            value={n.template}
            onChange={(template) => onChange({ template })}
          />
        </Field>
      )}
      {n.kind === "join" && (
        <>
          <Field label="Inputs">
            <div className="w-24">
              <Input type="number" min={1} max={8} value={n.count} onChange={(e) => onChange({ count: clampInt(e.target.value, 8) })} />
            </div>
          </Field>
          <Field label="Between them" hint="\n is a new line. The inputs without text are left out.">
            <Input
              className="h-7 font-mono text-[12px]"
              value={n.separator.replaceAll("\n", "\\n")}
              onChange={(e) => onChange({ separator: e.target.value.replaceAll("\\n", "\n") })}
            />
          </Field>
        </>
      )}
      {n.kind === "switch" && <CheckFields label="Gives its yes input when" checks={["has_pr", "task_type", "label"]} node={n} onChange={onChange} />}
      {inputs.length > 0 && (
        <div className="space-y-1">
          <span className="block text-xs font-medium text-muted">Inputs</span>
          {inputs.map((k) => (
            <div key={k} className="flex items-center gap-2 text-[12px] text-muted">
              <span className="w-14 shrink-0 font-mono text-[11.5px]">{dataLabel(k)}</span>
              <div className="min-w-0 flex-1">
                <Wired graph={graph} node={n} input={k} onUnwire={onUnwire}>
                  <span className="text-[11.5px] text-faint">Nothing wired</span>
                </Wired>
              </div>
            </div>
          ))}
        </div>
      )}
      <p className="text-[11.5px] text-faint">
        A value is read when the step it goes into runs: a step's output is from its run, or the workflow's last run on the task that ran it.{" "}
        {uses ? `It goes into ${uses} input${uses === 1 ? "" : "s"}.` : "Wire it into an input to use it."}
      </p>
    </>
  )
}

function AgentFields(p: {
  project: Project
  configs: ReadonlyArray<ClaudeConfig>
  node: Extract<WorkflowNode, { readonly kind: "agent" }>
  graph: WorkflowGraph
  onChange: (patch: NodePatch) => void
  onUnwire: (input: string) => void
}) {
  const { project, node: n, graph, onChange, onUnwire } = p
  return (
    <>
      <Field label="Name">
        <Input className="h-7" value={n.name} maxLength={60} onChange={(e) => onChange({ name: e.target.value })} />
      </Field>
      <Field label="Output">
        <Select className={selectClass} value={n.output} onChange={(v) => onChange({ output: v === "verdict" ? "verdict" : "text" })}>
          <option value="text">Text: its last message</option>
          <option value="verdict">Verdict: pass, or the serious issues it found</option>
        </Select>
      </Field>
      <Field label="Tab" hint="The task panel tab its output shows in. Steps can share one.">
        <Input className="h-7" value={n.tab ?? ""} maxLength={30} placeholder="No tab" onChange={(e) => onChange({ tab: e.target.value || undefined })} />
      </Field>
      <div className="space-y-1.5">
        <span className="block text-xs font-medium text-muted">Agent</span>
        <ReviewerRow
          hostId={project.host_id}
          configs={p.configs}
          models={{ project: project.model }}
          value={{ claude_config_id: n.claude_config_id ? AgentConfigId.make(n.claude_config_id) : null, model: n.model ?? null, effort: n.effort ?? null }}
          onChange={(v) => v && onChange({ claude_config_id: v.claude_config_id ?? undefined, model: v.model ?? undefined, effort: v.effort ?? undefined })}
          removable={false}
        />
      </div>
      <Field
        label="Instructions"
        hint={
          <>
            Blank is the review instructions for a verdict, or "report on the work" for text. Templates: <code className="text-[11px]">{TEMPLATES}</code>.
          </>
        }
      >
        <Wired graph={graph} node={n} input="prompt" onUnwire={onUnwire}>
          <TemplateField graph={graph} self={n.id} rows={6} className="text-[12.5px]" value={n.prompt} onChange={(prompt) => onChange({ prompt })} />
        </Wired>
      </Field>
      <AgentStepTools
        project={project}
        configId={n.claude_config_id ?? null}
        skills={n.skills ?? []}
        disabled={n.disabled_mcp_servers ?? []}
        onChange={(patch) =>
          onChange({
            ...(patch.skills && { skills: patch.skills }),
            ...(patch.disabled_mcp_servers && { disabled_mcp_servers: patch.disabled_mcp_servers.length ? patch.disabled_mcp_servers : undefined }),
          })
        }
      />
      <Toggle checked={!!n.input_only} onChange={(v) => onChange({ input_only: v || undefined })} label="Work only on what the steps before it wrote" />
      <Toggle
        checked={!!n.keep_conversation}
        onChange={(v) => onChange({ keep_conversation: v || undefined })}
        label="Keep its conversation from one run to the next"
      />
      <p className="text-[11.5px] text-faint">
        It runs in a thread of its own on the task's worktree, with read-only tools,{" "}
        {n.keep_conversation
          ? "and each run goes on from the conversation it had the last time (a reviewer remembers what it found in the rounds before), while its agent, model and effort stay the same"
          : "in a fresh conversation each run"}
        . It's given the output of the agent steps before it{n.input_only ? ", and isn't told where the task's work is" : ""}.
      </p>
    </>
  )
}

function SplitFields(p: {
  node: Extract<WorkflowNode, { readonly kind: "split" }>
  graph: WorkflowGraph
  onChange: (patch: NodePatch) => void
  onRemovePath: (i: number) => void
}) {
  const { node: n, graph, onChange } = p
  const target = (port: string) => {
    const to = graph.edges.filter((e) => e.input === undefined && e.from === n.id && e.port === port).map((e) => graph.nodes.find((x) => x.id === e.to))
    return to.length ? to.map((x) => (x ? nodeTitle(x) : "?")).join(", ") : "Nothing connected"
  }
  return (
    <>
      <div className="space-y-1.5" data-testid="split-paths">
        <span className="block text-xs font-medium text-muted">Paths</span>
        {n.weights.map((w, i) => {
          const path = WORKFLOW_PATHS[i] ?? ""
          const letter = path.toUpperCase()
          const to = target(path)
          return (
            <div key={path} className="flex items-center gap-2 text-[12px]">
              <span className="w-4 shrink-0 font-medium text-fg">{letter}</span>
              <div className="w-20 shrink-0">
                <Input
                  type="number"
                  min={0}
                  max={WORKFLOW_MAX_WEIGHT}
                  className="h-7"
                  aria-label={`Weight of path ${letter}`}
                  value={w}
                  onChange={(e) => {
                    const next = Math.max(0, Math.min(WORKFLOW_MAX_WEIGHT, Number(e.target.value) || 0))
                    onChange({ weights: n.weights.map((x, k) => (k === i ? next : x)) })
                  }}
                />
              </div>
              <span className="w-10 shrink-0 text-right text-muted tabular-nums">{pathShare(n.weights, i)}%</span>
              <span className="min-w-0 flex-1 truncate text-faint" title={to}>
                → {to}
              </span>
              {n.weights.length > 2 && (
                <Button size="sm" variant="ghost" title={`Remove path ${letter}`} onClick={() => p.onRemovePath(i)}>
                  <Trash2 size={12} />
                </Button>
              )}
            </div>
          )
        })}
        {n.weights.length < WORKFLOW_PATHS.length && (
          <Button size="sm" variant="ghost" onClick={() => onChange({ weights: [...n.weights, 50] })}>
            <Plus size={12} /> Add a path
          </Button>
        )}
        {n.weights.reduce((a, w) => a + w, 0) <= 0 && <p className="text-[11.5px] text-red-400">Give a path a weight above 0.</p>}
      </div>
      <Toggle checked={!!n.each_run} onChange={(v) => onChange({ each_run: v || undefined })} label="Pick again each run" />
      <p className="text-[11.5px] text-faint">
        A run takes one of its paths at random, each as likely as its weight says (out of all of them), to compare two reviewers on the same kind of work, say.{" "}
        {n.each_run ? "Each run picks again." : "A task keeps the path it took the first time, so the same reviewer sees all of its rounds."} Its <i>path</i>{" "}
        value (and <code className="text-[11px]">{`{{${n.id}.path}}`}</code>) is the path it took: A, B…
      </p>
    </>
  )
}

export function NodeInspector(p: {
  project: Project
  node: WorkflowNode
  inputs: number
  graph: WorkflowGraph
  onUnwire: (input: string) => void
  onChange: (patch: NodePatch) => void
  onRemovePath: (i: number) => void
  onRename: (id: string) => void
  onRemove?: (() => void) | undefined
}) {
  const { node: n, graph, onChange, onUnwire } = p
  const configs = useAvailableConfigs(p.project.host_id, p.project.profile_id, p.project)
  const [id, setId] = useState(n.id)
  const style = KIND_STYLE[n.kind]
  return (
    <div className="space-y-3 text-[12.5px]">
      <div className={clsx("flex items-center gap-1.5 font-medium", style.tone)}>
        {style.icon}
        <span className="text-fg">{n.kind === "trigger" ? "Start" : nodeTitle(n)}</span>
        {p.onRemove && (
          <Button size="sm" variant="ghost" className="ml-auto" title="Remove this step" onClick={p.onRemove}>
            <Trash2 size={12} />
          </Button>
        )}
      </div>
      <Field label="Id" hint="How templates name its output, e.g. {{reviewer.text}}.">
        <Input
          className="h-7 font-mono text-[12px]"
          value={id}
          onChange={(e) => setId(e.target.value.replace(/[^A-Za-z0-9_-]/g, ""))}
          onBlur={() => (id ? p.onRename(id) : setId(n.id))}
        />
      </Field>
      {n.kind === "trigger" && (
        <p className="text-[11.5px] text-faint">
          Where a run you start from the task's details begins. Without a start, a workflow run by hand begins at its column for the task's column. Runs of
          their own begin at the columns.
        </p>
      )}
      {n.kind === "column" && <ColumnFields project={p.project} node={n} graph={graph} statuses={hostStatuses()} onChange={onChange} onUnwire={onUnwire} />}
      {isDataNode(n) && <ValueFields node={n} graph={graph} onChange={onChange} onUnwire={onUnwire} />}
      {n.kind === "condition" && (
        <>
          <CheckFields label="Checks whether" checks={WorkflowCheck.literals} node={n} onChange={onChange} />
          {n.check === "changed" && (
            <p className="text-[11.5px] text-faint">
              Yes when the task's branch or its agent's last run differ from the workflow's last finished run on it, and always when it's run by hand.
            </p>
          )}
        </>
      )}
      {n.kind === "agent" && <AgentFields project={p.project} configs={configs} node={n} graph={graph} onChange={onChange} onUnwire={onUnwire} />}
      {n.kind === "split" && <SplitFields node={n} graph={graph} onChange={onChange} onRemovePath={p.onRemovePath} />}
      {n.kind === "send_to_task" && (
        <>
          <Field
            label="Message"
            hint={
              <>
                Blank sends the serious issues the verdict steps found. Templates: <code className="text-[11px]">{TEMPLATES}</code>.
              </>
            }
          >
            <Wired graph={graph} node={n} input="message" onUnwire={onUnwire}>
              <TemplateField graph={graph} self={n.id} rows={5} className="text-[12.5px]" value={n.message} onChange={(message) => onChange({ message })} />
            </Wired>
          </Field>
          <Field
            label="Rounds"
            hint="How many times in a row it sends before its out of rounds outcome runs (or, with nothing connected, the task moves to Needs attention)."
          >
            <div className="w-24">
              <Input type="number" min={1} max={20} value={n.max_rounds} onChange={(e) => onChange({ max_rounds: clampInt(e.target.value, 20) })} />
            </div>
          </Field>
        </>
      )}
      {n.kind === "open_pr" && (
        <>
          <Field
            label="Title"
            hint={
              <>
                Blank is the task's key and title. Templates: <code className="text-[11px]">{TEMPLATES}</code>.
              </>
            }
          >
            <Wired graph={graph} node={n} input="title" onUnwire={onUnwire}>
              <TemplateField
                graph={graph}
                self={n.id}
                className="h-7"
                value={n.title}
                placeholder="{{task.key}}: {{task.title}}"
                onChange={(title) => onChange({ title })}
              />
            </Wired>
          </Field>
          <Field
            label="Body"
            hint="Blank is the task's agent's last message (or else the task's description), written by the board, not an agent. An agent step before it can write one: {{<step id>.text}}, or wire its text in."
          >
            <Wired graph={graph} node={n} input="body" onUnwire={onUnwire}>
              <TemplateField graph={graph} self={n.id} rows={5} className="text-[12.5px]" value={n.body} onChange={(body) => onChange({ body })} />
            </Wired>
          </Field>
          <Toggle checked={!!n.draft} onChange={(v) => onChange({ draft: v || undefined })} label="Open it as a draft" />
          <p className="text-[11.5px] text-faint">
            The board pushes the task's branch and opens its pull request into the branch it started from, as the project's GitHub account. <i>Had one</i> when
            the task has a pull request already; <i>failed</i> when its branch has no commits of its own, or GitHub refused.
          </p>
        </>
      )}
      {n.kind !== "trigger" && p.inputs > 1 && (
        <Field label="Runs when">
          <Select className={selectClass} value={n.join ?? "any"} onChange={(v) => onChange({ join: v === "all" ? "all" : undefined })}>
            <option value="any">Any of its inputs arrives</option>
            <option value="all">All of its inputs arrive</option>
          </Select>
        </Field>
      )}
      {n.kind === "trigger" && !p.onRemove && (
        <div className="flex items-center gap-1.5 text-[11.5px] text-faint">
          <Flag size={11} /> A workflow needs a start or a column.
        </div>
      )}
    </div>
  )
}
