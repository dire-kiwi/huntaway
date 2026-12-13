import { mutate, type CallError, type Methods } from "@huntaway/client"
import type { McpServer, McpServerConfig, ProjectId, Skill, SkillSource } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit, Option, Schema, type Effect } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import { ChevronDown, ChevronRight, GitBranch, Plus, RefreshCw, Trash2 } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"
import { useAction } from "../../../state/mutation"
import { Button, errorText, Field, Help, Input, Modal, parseJson, Select, SUBMIT_KEYS, Textarea, timeAgo, Toggle } from "../../ui"
import { rejectVoid, SaveFooter } from "../parts"

export type Change = Effect.Effect<unknown, CallError<keyof Methods>, AtomRegistry.AtomRegistry>
export type Save<A extends ReadonlyArray<unknown>> = (...args: A) => Change
export interface ServerBody {
  name: string
  config: McpServerConfig
}
export const rejectFailure = rejectVoid

export const serverSummary = (c: McpServerConfig) =>
  c.type === "http" || c.type === "sse" ? `${c.type} · ${c.url ?? ""}` : [c.command, ...(c.args ?? [])].join(" ")
export const describe = (i: Skill | McpServer) => ("content" in i ? i.description : serverSummary(i.config))

export const saveSkillMut = (hostId: string, project_id: ProjectId | null) => (skill: Skill | null, content: string) =>
  skill
    ? mutate("agentTools.updateSkill", hostId, { project_id, id: skill.id, skill: { content } })
    : mutate("agentTools.addSkill", hostId, { project_id, skill: { content } })

export const saveServerMut = (hostId: string, project_id: ProjectId | null) => (server: McpServer | null, b: ServerBody) =>
  server
    ? mutate("agentTools.updateServer", hostId, { project_id, id: server.id, server: b })
    : mutate("agentTools.addServer", hostId, { project_id, server: b })

export function ToolRow(p: {
  item: Skill | McpServer
  padded?: boolean | undefined
  onToggle?: ((enabled: boolean) => void) | undefined
  onAllowAll?: ((allow: boolean) => void) | undefined
  onEdit?: (() => void) | undefined
  onDelete?: (() => void) | undefined
  footer?: ReactNode | undefined
}) {
  const server = "auto_allow" in p.item ? p.item : null
  const muted = p.onToggle !== undefined && !p.item.enabled
  const row = (
    <div className={clsx("flex items-center gap-3", !p.padded && "px-3 py-2")}>
      {p.onToggle && <Toggle checked={p.item.enabled} onChange={p.onToggle} label="" />}
      <div className="min-w-0 flex-1">
        <div className={clsx("font-mono text-[12.5px]", muted && "text-faint")}>{p.item.name}</div>
        <div className={clsx("truncate text-faint", server ? (p.padded ? "font-mono text-[11.5px]" : "font-mono text-[11px]") : "text-[11.5px]")}>
          {describe(p.item)}
        </div>
      </div>
      {server && p.onAllowAll && (
        <label className="flex shrink-0 items-center gap-1.5 text-[11.5px] text-muted" title="Run this server's tools without asking for approval">
          <input type="checkbox" checked={server.auto_allow} onChange={(e) => p.onAllowAll?.(e.target.checked)} className="accent-accent" />
          Allow all tools
        </label>
      )}
      {p.onEdit && (
        <Button size="sm" variant="ghost" onClick={p.onEdit}>
          Edit
        </Button>
      )}
      {p.onDelete && (
        <Button size="sm" variant="ghost" onClick={p.onDelete} title="Delete">
          <Trash2 size={13} />
        </Button>
      )}
    </div>
  )
  return p.padded ? (
    <div className="space-y-1.5 px-3 py-2.5">
      {row}
      {p.footer}
    </div>
  ) : (
    row
  )
}

export function ToolSection<T extends Skill | McpServer, O extends { name: string }>(p: {
  title: string
  addLabel: string
  help: ReactNode
  items: ReadonlyArray<T>
  shared: ReactNode
  otherLabel: string
  otherItems: ReadonlyArray<O>
  disabled: ReadonlyArray<string>
  lastSeen?: string | undefined
  placeholder: string
  detail?: (item: O) => string | undefined
  onAdd: () => void
  onToggleOther: (name: string, on: boolean) => void
  renderRow: (item: T) => ReactNode
  editor: ReactNode
}) {
  const own = new Set(p.items.map((i) => i.name))
  return (
    <div className="space-y-3 rounded-xl border border-line p-4">
      <div className="flex items-center gap-1.5">
        <div className="text-[13px] font-medium">{p.title}</div>
        <Help label={p.title}>{p.help}</Help>
        <div className="ml-auto">
          <Button size="sm" onClick={p.onAdd}>
            <Plus size={13} /> {p.addLabel}
          </Button>
        </div>
      </div>
      {p.items.length > 0 && <div className="divide-y divide-line/70 rounded-md border border-line/70">{p.items.map(p.renderRow)}</div>}
      {p.shared}
      <OtherList
        label={p.otherLabel}
        items={p.otherItems.filter((i) => !own.has(i.name))}
        disabled={p.disabled}
        lastSeen={p.lastSeen}
        placeholder={p.placeholder}
        detail={p.detail}
        onToggle={p.onToggleOther}
      />
      {p.editor}
    </div>
  )
}

export function OtherList<T extends { name: string }>(p: {
  label: string
  items: ReadonlyArray<T>
  disabled: ReadonlyArray<string>
  lastSeen?: string | undefined
  placeholder: string
  detail?: ((item: T) => string | undefined) | undefined
  onToggle: (name: string, on: boolean) => void
}) {
  const [open, setOpen] = useState(false)
  const [filter, setFilter] = useState("")
  const [adding, setAdding] = useState("")
  const all = useMemo(() => {
    const names = new Set(p.items.map((i) => i.name))
    return [
      ...p.items.map((item) => ({ name: item.name, item })),
      ...p.disabled.filter((n) => !names.has(n)).map((name) => ({ name, item: undefined })),
    ].toSorted((a, b) => a.name.localeCompare(b.name))
  }, [p.items, p.disabled])
  const shown = all.filter((i) => i.name.toLowerCase().includes(filter.toLowerCase()))
  const off = all.filter((i) => p.disabled.includes(i.name)).length
  const add = () => {
    const name = adding.trim()
    if (name && !p.disabled.includes(name)) p.onToggle(name, false)
    setAdding("")
  }
  return (
    <div className="rounded-md border border-line/70">
      <button
        type="button"
        onClick={() => setOpen(!open)}
        className="flex w-full items-center gap-1.5 px-3 py-2 text-left text-[12.5px] text-muted hover:text-fg"
      >
        {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
        {p.label} from Claude configs, plugins and the repository
        <span className="ml-auto text-[11.5px] text-faint">{all.length ? `${all.length - off} on${off > 0 ? `, ${off} off` : ""}` : "none seen yet"}</span>
      </button>
      {open && (
        <div className="space-y-2.5 border-t border-line/70 px-3 py-2.5">
          {all.length > 10 && <Input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter" className="h-7 text-[12px]" />}
          {all.length > 0 && (
            <div className="max-h-72 space-y-1.5 overflow-y-auto">
              {shown.map((i) => {
                const more = i.item && p.detail?.(i.item)
                return (
                  <div key={i.name} className="flex items-center gap-2">
                    <Toggle
                      checked={!p.disabled.includes(i.name)}
                      onChange={(on) => p.onToggle(i.name, on)}
                      label={<span className={clsx("font-mono text-[12px]", p.disabled.includes(i.name) && "text-faint line-through")}>{i.name}</span>}
                    />
                    {more && <span className="truncate text-[11.5px] text-faint">{more}</span>}
                  </div>
                )
              })}
            </div>
          )}
          <div className="text-[11.5px] text-faint">
            {all.length > 0
              ? `What this project's agent runs have reported${p.lastSeen ? ` (last ${timeAgo(p.lastSeen)})` : ""}. `
              : "Listed once this project's agents have run. "}
            Turning one off denies it to the agents from their next message.
          </div>
          <form
            className="flex gap-2"
            onSubmit={(e) => {
              e.preventDefault()
              add()
            }}
          >
            <Input
              value={adding}
              onChange={(e) => setAdding(e.target.value)}
              placeholder={`Turn off another by name, e.g. ${p.placeholder}`}
              className="h-7 font-mono text-[12px]"
            />
            <Button size="sm" disabled={!adding.trim()}>
              Turn off
            </Button>
          </form>
        </div>
      )}
    </div>
  )
}

const SKILL_TEMPLATE = `---
name: my-skill
description: What this skill does, and when Claude should use it.
---

# My skill

Instructions for Claude to follow when it uses this skill.
`

export function SkillEditor({ skill, onSave, onClose }: { skill: Skill | null; onSave: Save<[skill: Skill | null, content: string]>; onClose: () => void }) {
  const [content, setContent] = useState(skill?.content ?? SKILL_TEMPLATE)
  const [{ busy, error: err }, run] = useAction()
  const save = () => void run(onSave(skill, content)).then((exit) => Exit.isSuccess(exit) && onClose())
  return (
    <Modal title={skill ? `Edit ${skill.name}` : "New skill"} onClose={onClose} onSubmit={save} width="max-w-3xl">
      <div className="space-y-3">
        <Field
          label="SKILL.md"
          hint={
            <>
              The frontmatter's <code>name</code> (lowercase letters, numbers and hyphens) names the skill, and Claude reads its <code>description</code> to
              decide when to use it. Other frontmatter, such as <code>allowed-tools</code>, works as in any skill.
            </>
          }
        >
          <Textarea rows={20} className="font-mono text-[12px]" value={content} onChange={(e) => setContent(e.target.value)} spellCheck={false} autoFocus />
        </Field>
        <SaveFooter
          error={err}
          left={<span className="mr-auto text-[11.5px] text-faint">{SUBMIT_KEYS} to save</span>}
          onCancel={onClose}
          submitLabel={skill ? "Save skill" : "Add skill"}
          busy={busy}
          onSubmit={save}
        />
      </div>
    </Modal>
  )
}

const toLines = (o: Readonly<Record<string, string>> | undefined, sep: string) =>
  Object.entries(o ?? {})
    .map(([k, v]) => `${k}${sep}${v}`)
    .join("\n")

function fromLines(text: string, sep: string, what: string): Record<string, string> | undefined {
  const out: Record<string, string> = {}
  const s = sep.trim()
  for (const line of text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean)) {
    const i = line.indexOf(s)
    if (i <= 0) throw new Error(`Each ${what} line needs ${s}: ${line}`)
    out[line.slice(0, i).trim()] = line.slice(i + s.length).trim()
  }
  return Object.keys(out).length ? out : undefined
}

type McpForm = { type: "stdio" | "http" | "sse"; command: string; args: string; env: string; url: string; headers: string }

const toForm = (c: McpServerConfig): McpForm => ({
  type: c.type ?? (c.url ? "http" : "stdio"),
  command: c.command ?? "",
  args: (c.args ?? []).join("\n"),
  env: toLines(c.env, "="),
  url: c.url ?? "",
  headers: toLines(c.headers, ": "),
})

function fromForm(f: McpForm, base: McpServerConfig): McpServerConfig {
  const rest = Object.fromEntries(Object.entries(base).filter(([k]) => !["type", "command", "args", "env", "url", "headers"].includes(k)))
  if (f.type === "stdio") {
    const args = f.args
      .split("\n")
      .map((a) => a.trim())
      .filter(Boolean)
    const env = f.env.trim() ? fromLines(f.env, "=", "environment") : undefined
    return { ...rest, type: "stdio", command: f.command.trim(), ...(args.length ? { args } : {}), ...(env ? { env } : {}) }
  }
  const headers = f.headers.trim() ? fromLines(f.headers, ": ", "header") : undefined
  return { ...rest, type: f.type, url: f.url.trim(), ...(headers ? { headers } : {}) }
}

const encodePretty = Schema.encodeUnknownOption(Schema.fromJsonString(Schema.Unknown, { space: 2 }))
const prettyJson = (value: unknown): string => Option.getOrElse(encodePretty(value), () => "{}")

function parseConfig(text: string): McpServerConfig {
  const v = parseJson(text)
  if (typeof v !== "object" || v === null || Array.isArray(v)) throw new Error("The config must be a JSON object")
  return Object.fromEntries(Object.entries(v))
}

export function McpEditor({
  server,
  onSave,
  onClose,
}: {
  server: McpServer | null
  onSave: Save<[server: McpServer | null, b: ServerBody]>
  onClose: () => void
}) {
  const [name, setName] = useState(server?.name ?? "")
  const [base, setBase] = useState<McpServerConfig>(server?.config ?? {})
  const [form, setForm] = useState<McpForm>(toForm(server?.config ?? { type: "stdio" }))
  const [json, setJson] = useState<string | null>(null)
  const [saving, run] = useAction()
  const [invalid, setErr] = useState<string | null>(null)
  const set = <K extends keyof McpForm>(k: K, v: McpForm[K]) => setForm({ ...form, [k]: v })
  const switchMode = () => {
    setErr(null)
    try {
      if (json === null) setJson(prettyJson(fromForm(form, base)))
      else {
        const c = parseConfig(json)
        setBase(c)
        setForm(toForm(c))
        setJson(null)
      }
    } catch (e) {
      setErr(errorText(e))
    }
  }
  const save = () => {
    setErr(null)
    let body: ServerBody
    try {
      body = { name: name.trim(), config: json !== null ? parseConfig(json) : fromForm(form, base) }
    } catch (e) {
      setErr(errorText(e))
      return
    }
    void run(onSave(server, body)).then((exit) => Exit.isSuccess(exit) && onClose())
  }
  const textArea = (key: "args" | "env" | "headers", label: string, hint: string, placeholder: string) => (
    <Field label={label} hint={hint}>
      <Textarea
        rows={3}
        value={form[key]}
        onChange={(e) => set(key, e.target.value)}
        placeholder={placeholder}
        className="font-mono text-[12px]"
        spellCheck={false}
      />
    </Field>
  )
  return (
    <Modal title={server ? `Edit ${server.name}` : "Add MCP server"} onClose={onClose} onSubmit={save} width="max-w-xl">
      <div className="space-y-4">
        <div className="grid grid-cols-[1fr_140px] gap-3">
          <Field label="Name" hint="Its tools are named mcp__<name>__<tool>.">
            <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="github" className="font-mono text-[12px]" autoFocus />
          </Field>
          {json === null && (
            <Field label="Transport">
              <Select
                value={form.type}
                onChange={(v) => set("type", v === "http" || v === "sse" ? v : "stdio")}
                className="h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
              >
                <option value="stdio">stdio</option>
                <option value="http">HTTP</option>
                <option value="sse">SSE</option>
              </Select>
            </Field>
          )}
        </div>
        {json !== null ? (
          <Field
            label="Config"
            hint={
              <>
                An entry of <code>mcpServers</code>, as in <code>.mcp.json</code>.
              </>
            }
          >
            <Textarea rows={12} className="font-mono text-[12px]" value={json} onChange={(e) => setJson(e.target.value)} spellCheck={false} />
          </Field>
        ) : form.type === "stdio" ? (
          <>
            <Field label="Command" hint="Run on the project's host, in the agent's working directory.">
              <Input value={form.command} onChange={(e) => set("command", e.target.value)} placeholder="npx" className="font-mono text-[12px]" />
            </Field>
            {textArea("args", "Arguments", "One per line.", "-y\n@modelcontextprotocol/server-github")}
            {textArea("env", "Environment", "KEY=value, one per line.", "GITHUB_TOKEN=…")}
          </>
        ) : (
          <>
            <Field label="URL">
              <Input
                value={form.url}
                onChange={(e) => set("url", e.target.value)}
                placeholder="https://mcp.example.com/mcp"
                className="font-mono text-[12px]"
              />
            </Field>
            {textArea("headers", "Headers", "Name: value, one per line.", "Authorization: Bearer …")}
          </>
        )}
        <SaveFooter
          className="space-y-4"
          error={invalid ?? saving.error}
          left={
            <Button variant="ghost" className="mr-auto" onClick={switchMode}>
              {json === null ? "Edit as JSON" : "Edit as form"}
            </Button>
          }
          onCancel={onClose}
          submitLabel={server ? "Save server" : "Add server"}
          disabled={saving.busy || !name.trim()}
          onSubmit={save}
        />
      </div>
    </Modal>
  )
}

export function SourceCard(p: {
  source: SkillSource
  skills: ReadonlyArray<Skill>
  profiles: ReadonlyArray<{ id: string; name: string }>
  isOn: (profileId: string, id: string) => boolean
  updating: boolean
  renderSkill: (s: Skill) => ReactNode
  onSwitchAll: (profileId: string, on: boolean) => void
  onUpdate: () => void
  onRemove: () => void
}) {
  const [open, setOpen] = useState(p.skills.length <= 6)
  const { source } = p
  return (
    <div className="rounded-xl border border-line">
      <div className="space-y-1.5 px-3 py-2.5">
        <div className="flex items-center gap-3">
          <button type="button" onClick={() => setOpen(!open)} className="flex min-w-0 flex-1 items-center gap-2 text-left" aria-expanded={open}>
            {open ? <ChevronDown size={14} className="shrink-0 text-faint" /> : <ChevronRight size={14} className="shrink-0 text-faint" />}
            <div className="min-w-0">
              <div className="flex items-center gap-2 text-[12.5px] font-medium">
                <GitBranch size={12} className="shrink-0 text-faint" />
                <span className="truncate">{source.name}</span>
                <span className="shrink-0 text-[11.5px] font-normal text-faint">
                  {p.skills.length} skill{p.skills.length === 1 ? "" : "s"}
                </span>
              </div>
              <div className="truncate font-mono text-[11.5px] text-faint">{source.url}</div>
              <div className="truncate text-[11.5px] text-faint">
                {[
                  source.ref && `branch ${source.ref}`,
                  source.subdir && `folder ${source.subdir}`,
                  source.commit && `commit ${source.commit.slice(0, 7)}`,
                  source.synced_at && `updated ${timeAgo(source.synced_at)}`,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
            </div>
          </button>
          <Button size="sm" variant="ghost" onClick={p.onUpdate} disabled={p.updating} title="Clone the repository again and bring its skills up to date">
            <RefreshCw size={13} className={clsx(p.updating && "animate-spin")} /> {p.updating ? "Updating…" : "Update"}
          </Button>
          <Button size="sm" variant="ghost" onClick={p.onRemove} title="Remove the source and its skills">
            <Trash2 size={13} />
          </Button>
        </div>
        {source.error && <div className="text-[11.5px] text-red-400">The last update failed, so these skills are as they were: {source.error}</div>}
        {source.notes.length > 0 && (
          <details className="text-[11.5px] text-faint">
            <summary className="cursor-pointer">
              {source.notes.length} thing{source.notes.length === 1 ? "" : "s"} in the repository left out
            </summary>
            <ul className="mt-1 list-disc space-y-0.5 pl-5">
              {source.notes.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          </details>
        )}
        {p.profiles.length > 0 && p.skills.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] text-faint">
            All skills on by default in
            {p.profiles.map((pr) => {
              const count = p.skills.filter((s) => p.isOn(pr.id, s.id)).length
              const all = count === p.skills.length
              return (
                <button
                  key={pr.id}
                  type="button"
                  onClick={() => p.onSwitchAll(pr.id, !all)}
                  className={clsx(
                    "rounded-full border px-2 py-0.5 transition-colors",
                    all ? "border-accent/50 bg-accent/15 text-fg" : count ? "border-accent/30 text-muted" : "border-line text-faint hover:text-muted",
                  )}
                  title={
                    all
                      ? `All on by default in ${pr.name}'s projects. Click to turn them all off.`
                      : `${count} of ${p.skills.length} on in ${pr.name}. Click to turn them all on.`
                  }
                >
                  {pr.name}
                  {count > 0 && !all ? ` (${count})` : ""}
                </button>
              )
            })}
          </div>
        )}
      </div>
      {open && <div className="divide-y divide-line/70 border-t border-line/70">{p.skills.map(p.renderSkill)}</div>}
    </div>
  )
}

export function SourceAdder({ onAdd, onClose }: { onAdd: Save<[url: string, ref: string, subdir: string]>; onClose: () => void }) {
  const [url, setUrl] = useState("")
  const [ref, setRef] = useState("")
  const [subdir, setSubdir] = useState("")
  const [{ busy, error: err }, run] = useAction()
  const add = () => {
    if (!url.trim() || busy) return
    void run(onAdd(url.trim(), ref.trim(), subdir.trim())).then((exit) => Exit.isSuccess(exit) && onClose())
  }
  return (
    <Modal title="Add skills from a git repository" onClose={busy ? () => {} : onClose} onSubmit={add} width="max-w-xl">
      <div className="space-y-3">
        <Field
          label="Repository"
          hint={
            <>
              A git URL, or <code>owner/repo</code> for GitHub, as in <code>npx skills add</code>. It's cloned on this host with its git setup, so a private
              repository needs credentials there. Every folder with a <code>SKILL.md</code> in it becomes a skill, off until you switch it on. Skills are
              instructions (and scripts) your agents follow, so only add repositories you trust.
            </>
          }
        >
          <Input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="danyuchn/asd-ste100-skill" autoFocus spellCheck={false} disabled={busy} />
        </Field>
        <Field label="Branch or tag (optional)" hint="The repository's default branch if left empty.">
          <Input value={ref} onChange={(e) => setRef(e.target.value)} placeholder="main" spellCheck={false} disabled={busy} />
        </Field>
        <Field
          label="Subfolder (optional)"
          hint="Only the skills in this folder of the repository, for one that has several sets, such as a language each. The whole repository if left empty."
        >
          <Input value={subdir} onChange={(e) => setSubdir(e.target.value)} placeholder="skills/en" spellCheck={false} disabled={busy} />
        </Field>
        <SaveFooter
          error={err}
          left={<span className="mr-auto text-[11.5px] text-faint">{busy ? "Cloning…" : `${SUBMIT_KEYS} to add`}</span>}
          onCancel={onClose}
          cancelDisabled={busy}
          submitLabel={busy ? "Adding…" : "Add skills"}
          disabled={busy || !url.trim()}
          onSubmit={add}
        />
      </div>
    </Modal>
  )
}
