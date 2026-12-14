import { useAtomValue } from "@effect/atom-react"
import { agentSuffix, query, type HostAgentConfig as ClaudeConfig, type QueryResult } from "@huntaway/client"
import { AgentConfigId, ProjectId, type Reviewer } from "@huntaway/contracts"
import { clsx } from "clsx"
import { AsyncResult, Atom } from "effect/reactivity"
import { ChevronDown, ChevronRight, Plus, Trash2 } from "lucide-react"
import { useState, type ReactNode } from "react"
import { effortOptions, inheritedModel, modelOptions, modelPlaceholder, useAgentModels } from "../../agents"
import { useBoard } from "../../state/board"
import { ModelPicker } from "../layout/newTask/ModelPicker"
import { Button, IconButton, Input, plural, resultValue, Select, Textarea } from "../ui"

function withField<K extends "name" | "prompt" | "skills">(r: Reviewer, key: K, v: Reviewer[K] | undefined): Reviewer {
  const out: { -readonly [F in keyof Reviewer]: Reviewer[F] } = Object.assign({}, r)
  if (v === undefined) delete out[key]
  else Object.assign(out, { [key]: v })
  return out
}

export const DEFAULT_REVIEWER: Reviewer = { claude_config_id: null, model: null, effort: null }
const MAX_REVIEWERS = 6
const pickerClass = "h-7 rounded-md border border-line bg-panel px-1.5 text-[12.5px] text-fg outline-none"

export interface InheritedModels {
  project?: string | null | undefined
  profile?: string | null | undefined
}

export function reviewerLabel(r: Reviewer, configs: ReadonlyArray<Pick<ClaudeConfig, "id" | "name">>): string {
  const config = r.claude_config_id ? (configs.find((c) => c.id === r.claude_config_id)?.name ?? "Deleted config (uses the task's)") : "The task's config"
  const own = [r.prompt?.trim() ? "own instructions" : null, r.skills?.length ? plural(r.skills.length, "skill") : null]
  return [config, r.model ?? "default model", r.effort ? `${r.effort} effort` : "default effort", ...own].filter(Boolean).join(" · ")
}

export interface ReviewerExtras {
  skills: string[]
  inherited: string
}

const noProjectTools: Atom.Atom<QueryResult<"agentTools.project">> = Atom.make<QueryResult<"agentTools.project">>(AsyncResult.initial())
const noBoardTools: Atom.Atom<QueryResult<"agentTools.get">> = Atom.make<QueryResult<"agentTools.get">>(AsyncResult.initial())

export function useReviewerExtras(hostId: string, projectId?: string, inherited?: string | null): ReviewerExtras | null {
  const own = resultValue(useAtomValue(projectId ? query("agentTools.project", hostId, { project_id: ProjectId.make(projectId) }) : noProjectTools))
  const board = resultValue(useAtomValue(projectId ? noBoardTools : query("agentTools.get", hostId, undefined)))
  const defaults = resultValue(useAtomValue(query("host.defaultPrompts", hostId, undefined)))
  const list = own ? [...own.skills, ...own.global_skills.filter((x) => x.enabled)] : board?.skills.filter((x) => x.enabled)
  if (!defaults || !list) return null
  return { skills: [...new Set(list.map((x) => x.name))].toSorted(), inherited: inherited?.trim() ? inherited : defaults.review_prompt }
}

function useRowIds(length: number): [ReadonlyArray<number>, (i: number) => void] {
  const [rows, setRows] = useState(() => ({ ids: Array.from({ length }, (_, i) => i), next: length }))
  let ids = rows.ids
  if (ids.length !== length) {
    const added = Math.max(0, length - ids.length)
    ids = [...ids, ...Array.from({ length: added }, (_, k) => rows.next + k)].slice(0, length)
    setRows({ ids, next: rows.next + added })
  }
  return [ids, (i) => setRows({ ids: ids.filter((_, j) => j !== i), next: rows.next })]
}

function EditableList({
  value,
  onChange,
  addLabel,
  className,
  renderRow,
}: {
  value: ReadonlyArray<Reviewer>
  onChange: (v: Reviewer[]) => void
  addLabel: string
  className: string
  renderRow: (r: Reviewer, key: number | undefined, onRowChange: (v: Reviewer | null) => void, removable: boolean) => ReactNode
}) {
  const list = value.length ? value : [DEFAULT_REVIEWER]
  const [ids, removed] = useRowIds(list.length)
  const change = (i: number, r: Reviewer | null): void => {
    if (!r) removed(i)
    onChange(r ? list.map((x, j) => (j === i ? r : x)) : list.filter((_, j) => j !== i))
  }
  return (
    <div className={className}>
      {list.map((r, i) => renderRow(r, ids[i], (v) => change(i, v), list.length > 1))}
      {list.length < MAX_REVIEWERS && (
        <Button size="sm" variant="ghost" onClick={() => onChange([...list, DEFAULT_REVIEWER])}>
          <Plus size={12} /> {addLabel}
        </Button>
      )}
    </div>
  )
}

type ListProps = {
  hostId: string
  configs: ReadonlyArray<ClaudeConfig>
  models: InheritedModels
  value: ReadonlyArray<Reviewer>
  onChange: (v: Reviewer[]) => void
}

export function ReviewerList({ hostId, configs, models, value, onChange, extras }: ListProps & { extras?: ReviewerExtras | null | undefined }) {
  return (
    <EditableList
      value={value}
      onChange={onChange}
      addLabel="Add reviewer"
      className="space-y-2"
      renderRow={(r, key, onRow, removable) => (
        <ReviewerRow key={key} hostId={hostId} configs={configs} models={models} value={r} onChange={onRow} removable={removable} extras={extras} />
      )}
    />
  )
}

const parseSkills = (text: string): string[] => [
  ...new Set(
    text
      .split(/[\s,]+/)
      .map((k) => k.replace(/^[/$]+/, ""))
      .filter(Boolean),
  ),
]

function SkillsInput({
  listId,
  skills,
  value,
  onChange,
  title,
  placeholder,
  ariaLabel,
}: {
  listId: string
  skills?: ReadonlyArray<string> | undefined
  value: ReadonlyArray<string>
  onChange: (next: string[]) => void
  title: string
  placeholder: string
  ariaLabel?: string | undefined
}) {
  const [draft, setDraft] = useState(value.join(", "))
  const joined = value.join(",")
  const [seen, setSeen] = useState(joined)
  if (seen !== joined) {
    setSeen(joined)
    if (parseSkills(draft).join(",") !== joined) setDraft(value.join(", "))
  }
  return (
    <>
      <Input
        className="h-7 text-[12.5px]"
        aria-label={ariaLabel}
        title={title}
        placeholder={placeholder}
        list={skills?.length ? listId : undefined}
        value={draft}
        onChange={(e) => {
          setDraft(e.target.value)
          onChange(parseSkills(e.target.value))
        }}
      />
      {skills?.length ? (
        <datalist id={listId}>
          {skills.map((k) => (
            <option key={k} value={k} />
          ))}
        </datalist>
      ) : null}
    </>
  )
}

export function SummarizerList({ hostId, configs, models, value, onChange, skills }: ListProps & { skills?: string[] | undefined }) {
  return (
    <EditableList
      value={value}
      onChange={onChange}
      addLabel="Add summarizer"
      className="space-y-2.5"
      renderRow={(r, key, onRow, removable) => (
        <SummarizerRow key={key} hostId={hostId} configs={configs} models={models} value={r} onChange={onRow} removable={removable} skills={skills} />
      )}
    />
  )
}

function SummarizerRow({
  hostId,
  configs,
  models,
  value,
  onChange,
  removable,
  skills,
}: {
  hostId: string
  configs: ReadonlyArray<ClaudeConfig>
  models: InheritedModels
  value: Reviewer
  onChange: (v: Reviewer | null) => void
  removable: boolean
  skills?: string[] | undefined
}) {
  const [open, setOpen] = useState(!!value.prompt)
  return (
    <div className="space-y-1.5 rounded-md border border-line p-2">
      <ReviewerRow hostId={hostId} configs={configs} models={models} value={value} onChange={onChange} removable={removable} />
      <div className="flex flex-wrap items-center gap-2">
        <div className="w-40">
          <Input
            className="h-7 text-[12.5px]"
            title="What to call this summarizer where its summary is shown"
            placeholder="Name"
            value={value.name ?? ""}
            onChange={(e) => onChange(withField(value, "name", e.target.value || undefined))}
          />
        </div>
        <div className="min-w-48 flex-1">
          <SkillsInput
            listId={`skills-${hostId}`}
            skills={skills}
            value={value.skills ?? []}
            onChange={(next) => onChange(withField(value, "skills", next))}
            title="Skills it uses while writing the summary, separated by commas"
            placeholder="Skills to use, e.g. tldr, changelog"
          />
        </div>
        <Button size="sm" variant="ghost" onClick={() => setOpen(!open)}>
          {open ? "Hide prompt" : value.prompt ? "Prompt" : "Add a prompt"}
        </Button>
      </div>
      {open && (
        <Textarea
          rows={4}
          className="text-[12.5px]"
          placeholder="How to write the summary. Replaces the board's instructions (what to cover, how long, its format); the board still asks it to end with only the summary."
          value={value.prompt ?? ""}
          onChange={(e) => onChange(withField(value, "prompt", e.target.value || undefined))}
        />
      )}
    </div>
  )
}

export function ReviewerRow({
  hostId,
  configs,
  models: inherit,
  value,
  onChange,
  removable,
  extras,
}: {
  hostId: string
  configs: ReadonlyArray<ClaudeConfig>
  models: InheritedModels
  value: Reviewer
  onChange: (v: Reviewer | null) => void
  removable: boolean
  extras?: ReviewerExtras | null | undefined
}) {
  const [open, setOpen] = useState(false)
  const config = configs.find((c) => c.id === value.claude_config_id)
  const models = useAgentModels(hostId, config)
  const hostSettings = useBoard((s) => s.hostSettings[hostId])
  const model = value.model ?? ""
  const efforts = effortOptions(config, models, model)
  const custom = !!value.prompt?.trim() || !!value.skills?.length
  return (
    <div className="space-y-1.5">
      <div className="flex flex-wrap items-center gap-2">
        <Select
          className={pickerClass}
          title="Agent config"
          value={value.claude_config_id ?? ""}
          onChange={(v) => onChange(Object.assign({}, value, { claude_config_id: v ? AgentConfigId.make(v) : null, model: null, effort: null }))}
        >
          <option value="">The task's config</option>
          {configs.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}
              {agentSuffix(c)}
            </option>
          ))}
          {value.claude_config_id && !config && <option value={value.claude_config_id}>Deleted config (uses the task's)</option>}
        </Select>
        <ModelPicker
          value={model}
          onChange={(m) => onChange(Object.assign({}, value, { model: m || null }))}
          options={modelOptions(config, models)}
          placeholder={modelPlaceholder(config)}
          inherited={inheritedModel(config, models, inherit.project, inherit.profile, hostSettings?.default_model)}
        />
        <Select className={pickerClass} title="Effort" value={value.effort ?? ""} onChange={(v) => onChange(Object.assign({}, value, { effort: v || null }))}>
          <option value="">{hostSettings?.default_effort ? `Default effort (${hostSettings.default_effort})` : "Default effort"}</option>
          {efforts.map((e) => (
            <option key={e} value={e}>
              {e} effort
            </option>
          ))}
          {value.effort && !efforts.includes(value.effort) && <option value={value.effort}>{value.effort} effort</option>}
        </Select>
        {extras && (
          <button
            type="button"
            className={clsx("flex h-7 items-center gap-0.5 rounded-md px-1.5 text-[12.5px] hover:text-fg", custom ? "text-accent" : "text-muted")}
            title={custom ? "It has instructions or skills of its own" : undefined}
            aria-expanded={open}
            onClick={() => setOpen(!open)}
          >
            {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
            Instructions and skills
          </button>
        )}
        {removable && (
          <IconButton title="Remove this reviewer" onClick={() => onChange(null)}>
            <Trash2 size={13} />
          </IconButton>
        )}
      </div>
      {extras && open && <ReviewerOptions hostId={hostId} value={value} onChange={onChange} extras={extras} />}
    </div>
  )
}

function ReviewerOptions({ hostId, value, onChange, extras }: { hostId: string; value: Reviewer; onChange: (v: Reviewer) => void; extras: ReviewerExtras }) {
  return (
    <div className="space-y-2 rounded-md border border-line p-2">
      <div className="space-y-1">
        <div className="flex items-center gap-2">
          <span className="text-xs font-medium text-muted">What it looks for</span>
          <span className="text-[11px] text-faint">{value.prompt?.trim() ? "Its own" : "The default"}</span>
          {!!value.prompt?.trim() && (
            <button type="button" className="ml-auto text-[12px] text-muted hover:text-fg" onClick={() => onChange(withField(value, "prompt", undefined))}>
              Reset to default
            </button>
          )}
        </div>
        <Textarea
          rows={4}
          className="text-[12.5px]"
          aria-label="What it looks for"
          value={value.prompt ?? extras.inherited}
          onChange={(e) => onChange(withField(value, "prompt", e.target.value === extras.inherited ? undefined : e.target.value))}
        />
      </div>
      <div className="space-y-1">
        <span className="block text-xs font-medium text-muted">Skills it uses</span>
        <SkillsInput
          listId={`reviewer-skills-${hostId}`}
          skills={extras.skills}
          value={value.skills ?? []}
          onChange={(next) => onChange(withField(value, "skills", next))}
          ariaLabel="Skills it uses"
          title="Skills it uses while it reviews, separated by commas"
          placeholder="e.g. security-review, code-review"
        />
        <span className="block text-xs text-faint">
          The board's skills among them are on in its thread, whether or not they are for the project. Its own change from the next review.
        </span>
      </div>
    </div>
  )
}

export function InheritPicker({ own, onChange, what, profileHas }: { own: boolean; onChange: (own: boolean) => void; what: string; profileHas: string }) {
  return (
    <div className="space-y-1.5">
      <Select className={pickerClass} title={`Whose ${what}`} value={own ? "own" : "profile"} onChange={(v) => onChange(v === "own")}>
        <option value="profile">The profile's {what}</option>
        <option value="own">This project's own {what}</option>
      </Select>
      {!own && <div className="text-[12.5px] text-muted">{profileHas}</div>}
    </div>
  )
}
