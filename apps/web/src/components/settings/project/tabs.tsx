import { useAtomValue } from "@effect/atom-react"
import {
  AGENTS,
  LABELS,
  PERMISSION_MODES,
  query,
  STATUSES,
  workflowsAtom,
  type DocumentType,
  type HostAgentConfig as ClaudeConfig,
  type HostProfile as Profile,
  type HostProject as Project,
} from "@huntaway/client"
import {
  Agent,
  AgentConfigId,
  PermissionMode,
  WatchPullRequests,
  type DefaultPrompts,
  type MergedWorktreeResult,
  type Reviewer,
  type SystemPromptOptions,
  type Workflow,
} from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit, Schema } from "effect"
import { Archive, Loader2, Trash2 } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useBoard } from "../../../state/board"
import { useMutation } from "../../../state/mutation"
import { profileConfigLabel, useShallow } from "../../boardHelpers"
import { DEFAULT_REVIEWER, InheritPicker, ReviewerList, reviewerLabel, SummarizerList, useReviewerExtras } from "../../task/Reviewers"
import { Button, Field, Help, Input, resultError, resultValue, Select, Textarea, Toggle, ToggleField } from "../../ui"
import { ConfigPicker } from "../ClaudeConfigs"
import { GithubAccountSelect, OutputStyleInput } from "../hosts/profileFields"
import { Group, selectClass } from "../parts"
import type { ProjectForm, SetField } from "./ProjectSettings"

const isMode = Schema.is(PermissionMode)
const isAgent = Schema.is(Agent)
const isWatch = Schema.is(WatchPullRequests)
const mono = "font-mono text-[12px]"
const pickerClass = "h-7 rounded-md border border-line bg-panel px-1.5 text-[12.5px] text-fg outline-none"

function InheritBool(p: {
  label: string
  help: string
  value: boolean | null
  profileVal: boolean | undefined
  onText: string
  offText: string
  onChange: (v: boolean | null) => void
}) {
  return (
    <Field label={p.label} help={p.help}>
      <Select
        value={p.value == null ? "profile" : p.value ? "on" : "off"}
        onChange={(v) => p.onChange(v === "profile" ? null : v === "on")}
        className={selectClass}
      >
        <option value="profile">The profile's setting ({p.profileVal ? p.onText.toLowerCase() : p.offText.toLowerCase()})</option>
        <option value="on">{p.onText}</option>
        <option value="off">{p.offText}</option>
      </Select>
    </Field>
  )
}

export function GeneralTab(p: {
  project: Project
  form: ProjectForm
  groups: ReadonlyArray<string>
  repoChanged: boolean
  moveRepo: boolean
  setMoveRepo: (v: boolean) => void
  onArchive: () => void
  onDelete: () => void
  set: SetField
}) {
  const { project, form, set } = p
  return (
    <>
      <div className="space-y-2">
        <div className="grid grid-cols-[1fr_120px] gap-3">
          <Field label="Name">
            <Input value={form.name} onChange={(e) => set("name", e.target.value)} />
          </Field>
          <Field label="Key">
            <Input value={form.key} maxLength={10} onChange={(e) => set("key", e.target.value.toUpperCase())} />
          </Field>
        </div>
        {(form.key !== project.key || project.former_keys.length > 0) && (
          <div className="text-xs text-faint">
            Task keys change with the key. Old ones still find their tasks
            {project.former_keys.length ? ` (${project.former_keys.toReversed().join(", ")})` : ""}.
          </div>
        )}
      </div>
      <Field label="Group" help="Projects in a group are together on the sidebar, and the group has a board of all their tasks.">
        <Input value={form.group_name ?? ""} placeholder="No group" list="project-groups" onChange={(e) => set("group_name", e.target.value)} />
        <datalist id="project-groups">
          {p.groups.map((g) => (
            <option key={g} value={g} />
          ))}
        </datalist>
      </Field>
      <Group title="Folders">
        <div className="space-y-2">
          <Field
            label="Repository path"
            help="Change it when the project's folder has moved: it must be the same repository, and task worktrees are reconnected to it. Or have the board move the folder there."
            hint={p.repoChanged && p.moveRepo ? `The folder moves here from ${project.repo_path}. Stop the project's agents first.` : undefined}
          >
            <Input className={mono} value={form.repo_path} onChange={(e) => set("repo_path", e.target.value)} />
          </Field>
          {p.repoChanged && <Toggle checked={p.moveRepo} onChange={p.setMoveRepo} label="Move the folder there" />}
        </div>
        <Field label="Scratch folder">
          <Input className={mono} value={form.scratch_path} readOnly />
        </Field>
      </Group>
      <div className="space-y-3 rounded-xl border border-red-500/30 p-4">
        <h3 className="text-[13px] font-semibold">Danger zone</h3>
        <div className="flex items-center gap-3">
          <div className="flex-1 text-[12px] text-faint">Off the board until it&apos;s unarchived in Settings. Everything is kept.</div>
          <Button className="shrink-0" onClick={p.onArchive}>
            <Archive size={13} /> Archive project
          </Button>
        </div>
        <div className="flex items-center gap-3">
          <div className="flex-1 text-[12px] text-faint">Deletes its tasks, their threads and their worktrees.</div>
          <Button variant="danger" className="shrink-0" onClick={p.onDelete}>
            <Trash2 size={13} /> Delete project
          </Button>
        </div>
      </div>
    </>
  )
}

export function AgentsTab({ form, profile, hostMode, set }: { form: ProjectForm; profile: Profile | undefined; hostMode: PermissionMode; set: SetField }) {
  const configLabel = useBoard((s) => (profile ? profileConfigLabel(s, profile) : ""))
  const ownConfigs = form.claude_config_ids != null
  return (
    <>
      <div className="space-y-2">
        <Field label="Agent configs" help="The configs new tasks pick from. With more than one, a new task asks which, starting with the default.">
          <Select
            value={ownConfigs ? "own" : "profile"}
            onChange={(v) => set("claude_config_ids", v === "own" ? (profile?.claude_config_ids ?? []).map((id) => AgentConfigId.make(id)) : null)}
            className={selectClass}
          >
            <option value="profile">The profile's ({configLabel})</option>
            <option value="own">This project's own</option>
          </Select>
        </Field>
        {ownConfigs && (
          <ConfigPicker
            hostId={form.host_id}
            value={form.claude_config_ids ?? []}
            onChange={(ids) =>
              set(
                "claude_config_ids",
                ids.map((id) => AgentConfigId.make(id)),
              )
            }
          />
        )}
      </div>
      <Field label="Model">
        <Input value={form.model ?? ""} placeholder="The profile's default" onChange={(e) => set("model", e.target.value)} />
      </Field>
      <Field
        label="Output style"
        help={
          <>
            How the project&apos;s Claude agents write their replies (Claude Code&apos;s <code>/output-style</code>), unless a task picks its own with{" "}
            <code>/output-style</code>. Review threads keep Claude Code&apos;s. Blank follows the profile.
          </>
        }
      >
        <OutputStyleInput
          value={form.output_style ?? ""}
          placeholder={`The profile's (${profile?.default_output_style || "Claude Code's settings"})`}
          onChange={(v) => set("output_style", v)}
        />
      </Field>
      <Field
        label="Permission mode"
        help="What agents may do without asking. With Ask, tool approvals show in the thread and flag the task as needing attention."
      >
        <Select value={form.permission_mode ?? ""} onChange={(v) => set("permission_mode", isMode(v) ? v : null)} className={selectClass}>
          <option value="">The host's default ({PERMISSION_MODES.find((m) => m.id === hostMode)?.label})</option>
          {PERMISSION_MODES.map((m) => (
            <option key={m.id} value={m.id}>
              {m.label} — {m.description}
            </option>
          ))}
        </Select>
      </Field>
      <Field label="GitHub account" help="The account the project's agents act as on GitHub, through their gh tools.">
        <GithubAccountSelect
          hostId={form.host_id}
          value={form.github_account ?? ""}
          onChange={(a) => set("github_account", a || null)}
          inherit={(active) => `The profile's (${profile?.github_account || (active ? `gh's active account, ${active}` : "gh's active account")})`}
        />
      </Field>
      <ToggleField
        checked={form.unlimited_agent_messages ?? false}
        onChange={(v) => set("unlimited_agent_messages", v)}
        label="Let agents keep waking each other without you"
        help="Normally, once agents have woken each other 3 times in a row by messages or tasks they start, the board stops them until you write to one. Turned on, there's no limit: they can keep waking each other, and using tokens, without you. With a task in another project, the limit goes only if that project has this on too. Agents can't change this setting."
      />
    </>
  )
}

export function WorktreesTab({ project, form, set }: { project: Project; form: ProjectForm; set: SetField }) {
  const [{ busy, error: err }, remove] = useMutation("projects.removeMergedWorktrees")
  const [results, setResults] = useState<ReadonlyArray<MergedWorktreeResult> | null>(null)
  const removed = results?.filter((r) => r.removed).length ?? 0
  return (
    <>
      <div className="space-y-1">
        <Toggle checked={form.use_worktrees} onChange={(v) => set("use_worktrees", v)} label="New tasks use their own git worktree" />
        {!project.is_git && form.use_worktrees && (
          <div className="text-[12px] text-faint">The folder isn&apos;t a git repository yet. New tasks get worktrees once it is.</div>
        )}
      </div>
      <div className="grid grid-cols-2 gap-3">
        <Field label="Base branch" help="The branch new tasks' branches start from.">
          <Input className={mono} value={form.base_branch ?? ""} placeholder="current HEAD" onChange={(e) => set("base_branch", e.target.value)} />
        </Field>
        <Field label="Worktrees folder">
          <Input className={mono} value={form.worktrees_root} onChange={(e) => set("worktrees_root", e.target.value)} />
        </Field>
      </div>
      <Group title="New worktrees">
        <div className="grid grid-cols-2 gap-3">
          <Field
            label="Files to copy"
            help={
              <>
                Git-ignored files copied from the repository into each new worktree, before the setup script. One .gitignore-style pattern per line:{" "}
                <code>.env</code> at any depth, <code>/.env</code> only at the top. A <code>.worktreeinclude</code> in the repository is read too.
              </>
            }
          >
            <Textarea
              rows={4}
              className={mono}
              placeholder={".env\n/config/*.local.json"}
              value={form.copy_files}
              onChange={(e) => set("copy_files", e.target.value)}
            />
          </Field>
          <Field
            label="Folders to link"
            help="Git-ignored folders linked into each new worktree instead of copied, one path per line. Changes made through a link change the original."
          >
            <Textarea
              rows={4}
              className={mono}
              placeholder={"node_modules\nmodels/cache"}
              value={form.link_folders}
              onChange={(e) => set("link_folders", e.target.value)}
            />
          </Field>
        </div>
        <Field
          label="Setup script"
          help={
            <>
              Runs with bash in each new worktree, e.g. to install dependencies. Variables: <code>$IA_REPO_PATH</code>, <code>$IA_WORKTREE_PATH</code>,{" "}
              <code>$IA_BRANCH</code>, <code>$IA_TASK_ID</code>, <code>$IA_TASK_NUMBER</code>, <code>$IA_PROJECT_KEY</code>.
            </>
          }
        >
          <Textarea rows={5} className={mono} placeholder="npm install" value={form.setup_script} onChange={(e) => set("setup_script", e.target.value)} />
        </Field>
      </Group>
      <Group title="Removing worktrees">
        <Field label="Teardown script" help="Runs in a worktree before it's removed, e.g. to stop dev servers or drop a database.">
          <Textarea
            rows={3}
            className={mono}
            placeholder="docker compose down"
            value={form.teardown_script}
            onChange={(e) => set("teardown_script", e.target.value)}
          />
        </Field>
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <Button
              size="sm"
              disabled={busy}
              onClick={() => void remove(project.host_id, { id: project.id }).then((exit) => Exit.isSuccess(exit) && setResults(exit.value))}
            >
              {busy && <Loader2 size={12} className="animate-spin" />} Remove merged worktrees
            </Button>
            <Help label="Remove merged worktrees">
              Removes the worktrees of done tasks whose work is merged and that have nothing uncommitted or untracked. The tasks and their branches are kept,
              and a worktree is set up again if its task&apos;s agent runs again.
            </Help>
            {results && (
              <span className="text-[12px] text-muted">
                {results.length === 0 ? "No done tasks have worktrees." : `Removed ${removed}, kept ${results.length - removed}.`}
              </span>
            )}
          </div>
          {err && <div className="text-xs text-red-400">{err}</div>}
          {results && results.length > 0 && (
            <ul className="space-y-0.5 text-[12px]">
              {results.map((r) => (
                <li key={r.task_id} className="flex gap-2">
                  <span className={clsx("shrink-0 font-mono", r.removed ? "text-emerald-400" : "text-faint")}>
                    {project.key}-{r.number}
                  </span>
                  <span className="min-w-0 truncate">{r.title}</span>
                  <span className="ml-auto max-w-[55%] shrink-0 truncate text-faint" title={r.detail}>
                    {r.removed ? `removed, ${r.detail}` : `kept: ${r.detail}`}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
      </Group>
    </>
  )
}

const PROMPTS: { field: keyof DefaultPrompts; label: string; help: string }[] = [
  { field: "start_prompt", label: "Start prompt", help: "Sent to a task's agent when the task starts (In progress), after its title and description." },
  {
    field: "review_prompt",
    label: "Review prompt",
    help: "What a reviewer looks for (In review), when reviews are on. The board adds where the changes are and how to report the verdict.",
  },
  {
    field: "merge_prompt",
    label: "Merge prompt",
    help: "How the agent merges (Ready for merge). The board adds which branch to merge into which, and moving the task to Done.",
  },
]

export function PromptsTab({ project, form, set }: { project: Project; form: ProjectForm; set: SetField }) {
  const defRes = useAtomValue(query("host.defaultPrompts", form.host_id, undefined))
  const defaults = resultValue(defRes)
  const defErr = resultError(defRes)
  const [type, setType] = useState<NonNullable<SystemPromptOptions["type"]>>("task")
  const [labels, setLabels] = useState<ReadonlyArray<DocumentType>>([])
  const [worktree, setWorktree] = useState<boolean | null>(null)
  const [runtime, setRuntime] = useState<Agent | null>(null)
  const [plan, setPlan] = useState<boolean | null>(null)
  const worktrees = worktree ?? (project.use_worktrees && project.is_git)
  const options: SystemPromptOptions = {
    type,
    labels,
    ...(type === "task" ? { worktree: worktrees } : {}),
    ...(runtime ? { runtime } : {}),
    ...(plan === null ? {} : { permission_mode: plan ? "plan" : "default" }),
  }
  const sysRes = useAtomValue(query("projects.systemPrompt", project.host_id, { id: project.id, options }))
  const sysErr = resultError(sysRes)
  const read = resultValue(sysRes)
  const [preview, setPreview] = useState(read)
  if (read !== undefined && read !== preview) setPreview(read)
  const shownRuntime = runtime ?? preview?.runtime ?? "claude"
  return (
    <>
      <div className="space-y-5">
        {defErr && <div className="text-xs text-red-400">Couldn&apos;t load the default prompts: {defErr}</div>}
        {defaults &&
          PROMPTS.map(({ field, label, help }) => {
            const own = form[field]
            const custom = own != null
            return (
              <div key={field} className="space-y-1.5">
                <div className="flex items-center gap-1.5">
                  <span className="text-xs font-medium text-muted">{label}</span>
                  <Help label={label}>{help}</Help>
                  <span className={clsx("ml-0.5 rounded px-1.5 text-[11px]", custom ? "bg-accent/15 text-accent" : "bg-line text-faint")}>
                    {custom ? "Custom" : "Default"}
                  </span>
                  {custom && (
                    <button type="button" className="ml-auto text-[12px] text-muted hover:text-fg" onClick={() => set(field, null)}>
                      Reset to default
                    </button>
                  )}
                </div>
                <Textarea
                  rows={4}
                  className="text-[12.5px]"
                  aria-label={label}
                  value={own ?? defaults[field]}
                  onChange={(e) => set(field, e.target.value === defaults[field] ? null : e.target.value)}
                />
              </div>
            )
          })}
      </div>
      <Group
        title="System prompt"
        help="What the board adds to the agent's own system prompt for a new thread in this project, with the options picked here and the project's saved settings. It's for the project's next task number, with a placeholder title and id, and isn't editable."
      >
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <Select className={pickerClass} title="Type" aria-label="Type" value={type} onChange={(v) => setType(v === "scratch" ? "scratch" : "task")}>
            <option value="task">Task</option>
            <option value="scratch">Scratch task</option>
          </Select>
          <Select className={pickerClass} title="Agent" aria-label="Agent" value={shownRuntime} onChange={(v) => isAgent(v) && setRuntime(v)}>
            {AGENTS.map((a) => (
              <option key={a.id} value={a.id}>
                {a.label}
              </option>
            ))}
          </Select>
          <div className="flex items-center gap-1" role="group" aria-label="Labels">
            {LABELS.map((l) => {
              const on = labels.includes(l)
              return (
                <button
                  key={l}
                  type="button"
                  aria-pressed={on}
                  onClick={() => setLabels(on ? labels.filter((x) => x !== l) : LABELS.filter((x) => x === l || labels.includes(x)))}
                  className={clsx(
                    "rounded-md border px-2 py-0.5 text-[12px]",
                    on ? "border-accent/50 bg-accent/15 text-accent" : "border-line text-muted hover:text-fg",
                  )}
                >
                  {l}
                </button>
              )
            })}
          </div>
          {type === "task" && <Toggle checked={worktrees} onChange={setWorktree} label="Own worktree" />}
          {shownRuntime !== "claude" && <Toggle checked={plan ?? preview?.permission_mode === "plan"} onChange={setPlan} label="Plan mode" />}
        </div>
        {sysErr ? (
          <div className="text-xs text-red-400">Couldn&apos;t load the system prompt: {sysErr}</div>
        ) : (
          <pre
            aria-label="System prompt"
            className={clsx(
              "max-h-96 overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-line bg-panel px-2.5 py-2 font-sans text-[12.5px] text-fg",
              !preview && "text-faint",
            )}
          >
            {preview?.text ?? "Loading…"}
          </pre>
        )}
      </Group>
    </>
  )
}

const summarizerLabel = (r: Reviewer, configs: ReadonlyArray<ClaudeConfig>) =>
  [r.name, reviewerLabel(r, configs), r.skills?.length ? `skills ${r.skills.join(", ")}` : "", r.prompt ? "own prompt" : ""].filter(Boolean).join(" · ")

function agentsInReview(w: Workflow): boolean {
  const g = w.graph
  const start = g.nodes.find((n) => n.kind === "column" && n.status === "in_review")
  const seen = new Set<string>(start ? [start.id] : [])
  const todo = [...seen]
  for (let id = todo.pop(); id !== undefined; id = todo.pop()) {
    for (const e of g.edges) {
      if (e.from !== id || e.input != null || seen.has(e.to)) continue
      const n = g.nodes.find((x) => x.id === e.to)
      if (!n || n.kind === "column") continue
      if (n.kind === "agent") return true
      seen.add(n.id)
      todo.push(n.id)
    }
  }
  return false
}

export function ReviewTab({ form, profile, set }: { form: ProjectForm; profile: Profile | undefined; set: SetField }) {
  const configs = useBoard(useShallow((s) => s.claudeConfigs.filter((c) => c.host_id === form.host_id)))
  const list = useAtomValue(workflowsAtom({ host_id: form.host_id, project_id: form.id })).data ?? []
  const revExtras = useReviewerExtras(form.host_id, form.id, form.review_prompt)
  const sumExtras = useReviewerExtras(form.host_id, form.id)
  const models = { project: form.model, profile: profile?.default_model }
  const profReviewers = profile?.reviewers.length ? profile.reviewers : [DEFAULT_REVIEWER]
  const profSummarizers = profile?.summarizers.length ? profile.summarizers : [DEFAULT_REVIEWER]

  const box = "flex items-start gap-1.5 rounded-md border border-line/70 bg-raised/40 p-2.5 text-[12px] text-muted"
  const note: ReactNode = form.use_workflows
    ? (() => {
        const reviewing = list.filter((w) => w.enabled && agentsInReview(w))
        return (
          <div className={box} data-testid="review-workflows-note">
            <p className="min-w-0 flex-1">
              This project uses workflows, so their steps review and summarise its tasks, not settings here.{" "}
              {reviewing.length
                ? `${reviewing.map((w) => `"${w.name}"`).join(", ")} ${reviewing.length === 1 ? "has" : "have"} agent steps in In review.`
                : "None that's on has agent steps in In review: start one from Review and summarise, or From the Review tab."}
            </p>
            <Help label="Reviews with workflows">
              Its tasks don&apos;t have the board&apos;s own Review tab or summary either: a workflow&apos;s agent steps show their output in tabs of their own
              (a step with the tab Review gives tasks a Review tab). They all come back if the project stops using workflows, in its Workflows tab.
            </Help>
          </div>
        )
      })()
    : (() => {
        const on = list.filter((w) => w.enabled)
        return on.length ? (
          <div className={box} data-testid="review-workflows-note">
            <p className="min-w-0 flex-1">
              {on.map((w) => `"${w.name}"`).join(", ")} only run{on.length === 1 ? "s" : ""} when run from a task.
            </p>
            <Help label="Workflows run by hand">
              Turn on <i>Use workflows instead of the board&apos;s default</i> in the Workflows tab for tasks moving across the board to start{" "}
              {on.length === 1 ? "it" : "them"}, in place of these settings.
            </Help>
          </div>
        ) : null
      })()

  return (
    <>
      {note}
      {!form.use_workflows && (
        <>
          <ToggleField
            checked={form.auto_review}
            onChange={(v) => set("auto_review", v)}
            label="Review each task's changes when its agent finishes"
            help="A reviewer agent checks the changes in its own thread while the task stays in In progress, and sends serious issues back to the task's agent to fix. Once the review passes, the task moves to In review."
          />
          <Field
            label="Fix rounds"
            help="How many times in a row a review's serious issues go back to the agent to fix. After that, the task moves to Needs attention."
          >
            <div className="w-24">
              <Input
                type="number"
                min={0}
                max={20}
                value={form.review_rounds}
                onChange={(e) => set("review_rounds", Math.max(0, Math.min(20, Math.floor(Number(e.target.value) || 0))))}
              />
            </div>
          </Field>
          <Field
            label="Reviewers"
            help="Each reviews in a thread of its own, with its own agent, instructions and skills. Once they've all finished, their serious issues go to the task's agent together."
          >
            <div className="space-y-2">
              <InheritPicker
                own={form.reviewers.length > 0}
                onChange={(v) => set("reviewers", v ? profReviewers : [])}
                what="reviewers"
                profileHas={profReviewers.map((r) => reviewerLabel(r, configs)).join("; ")}
              />
              {form.reviewers.length > 0 && (
                <ReviewerList
                  hostId={form.host_id}
                  configs={configs}
                  models={models}
                  value={form.reviewers}
                  onChange={(v) => set("reviewers", v)}
                  extras={revExtras}
                />
              )}
            </div>
          </Field>
          <Group title="Summaries">
            <ToggleField
              checked={form.auto_summary}
              onChange={(v) => set("auto_summary", v)}
              label="Summarise each task's changes once its review passes"
              help="An agent writes a summary of what changed in its own thread, which shows folded at the bottom of the task's thread. Summarise now, in that summary, writes one at any time."
            />
            <Field
              label="Summarizers"
              help="The agents that write the summaries, each in a thread of its own. Give them different skills or prompts to compare them. A quick, cheap model is usually enough."
            >
              <div className="space-y-2">
                <InheritPicker
                  own={form.summarizers.length > 0}
                  onChange={(v) => set("summarizers", v ? profSummarizers : [])}
                  what="summarizers"
                  profileHas={profSummarizers.map((r) => summarizerLabel(r, configs)).join("; ")}
                />
                {form.summarizers.length > 0 && (
                  <SummarizerList
                    hostId={form.host_id}
                    configs={configs}
                    models={models}
                    value={form.summarizers}
                    onChange={(v) => set("summarizers", v)}
                    skills={sumExtras?.skills}
                  />
                )}
              </div>
            </Field>
          </Group>
        </>
      )}
    </>
  )
}

export function PullRequestsTab({ form, profile, set }: { form: ProjectForm; profile: Profile | undefined; set: SetField }) {
  return (
    <>
      <ToggleField
        checked={form.pull_requests}
        onChange={(v) => set("pull_requests", v)}
        label="Open a pull request for each task"
        help="When the repository is on GitHub, a task's agent pushes its branch and opens a pull request before it finishes. Turned off, agents don't push or open one unless you ask, whatever the project's own instructions say."
      />
      <Field
        label="Watch pull requests in review"
        help="While a task is in In review, the board reads its pull request every couple of minutes and sends its agent what's new, which starts its turn. Comments and reviews count only from people who can push to the repository, not from bots or the agents' own GitHub account."
      >
        <Select value={form.watch_pull_requests} onChange={(v) => isWatch(v) && set("watch_pull_requests", v)} className={selectClass}>
          <option value="off">Off</option>
          <option value="failures">Failed checks and conflicts wake the agent</option>
          <option value="all">Failed checks, conflicts, comments and reviews wake the agent</option>
        </Select>
      </Field>
      <Field
        label="Pull request previews"
        help={
          <>
            Where each task&apos;s pull request is previewed, with <code>{"{pr}"}</code> for its number. The task&apos;s card links to it while it&apos;s in In
            review. A preview URL set by hand stays.
          </>
        }
      >
        <Input value={form.pr_preview_url ?? ""} placeholder="https://pr{pr}.example.com/" onChange={(e) => set("pr_preview_url", e.target.value)} />
      </Field>
      <Group title="Merging">
        <InheritBool
          label="Require GitHub approval"
          help="A task can only move to Ready for merge once its pull request has an approving review on GitHub, and none asking for changes. Tasks that get no pull request aren't held."
          value={form.require_pr_approval}
          profileVal={profile?.require_pr_approval}
          onText="Require an approving review"
          offText="No review needed"
          onChange={(v) => set("require_pr_approval", v)}
        />
        <InheritBool
          label="Approve merges"
          help="When a task moves to Ready for merge, its agent first summarizes what will be merged, and merges only once you approve in its thread. Denied, the task goes back to In review."
          value={form.merge_approval}
          profileVal={profile?.merge_approval}
          onText="Approve each merge first"
          offText="Merge without asking"
          onChange={(v) => set("merge_approval", v)}
        />
        <ToggleField
          checked={form.done_when_merged}
          onChange={(v) => set("done_when_merged", v)}
          label="Move a task to Done when its pull request is merged on GitHub"
          help="Checked every few minutes for tasks in In review or Needs attention. A merged one's worktree is removed too, if nothing in it would be lost; one closed without merging moves its task to Needs attention."
        />
      </Group>
    </>
  )
}

export function StatusScriptsTab({ form, set }: { form: ProjectForm; set: SetField }) {
  const columns = form.status_scripts
  return (
    <div className="space-y-4">
      <Field label="Any column" help="Runs on every move, before the column's own script.">
        <Textarea
          rows={2}
          className={mono}
          placeholder={'notify-send "$IA_TASK_KEY moved to $IA_NEW_STATUS"'}
          value={form.status_script}
          onChange={(e) => set("status_script", e.target.value)}
        />
      </Field>
      {STATUSES.map((s) => (
        <Field key={s.id} label={s.label}>
          <Textarea
            rows={2}
            className={mono}
            placeholder={`Runs when a task moves to ${s.label}`}
            value={columns[s.id] ?? ""}
            onChange={(e) => set("status_scripts", { ...columns, [s.id]: e.target.value })}
          />
        </Field>
      ))}
    </div>
  )
}
