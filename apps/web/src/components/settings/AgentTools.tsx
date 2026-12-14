import { useAtomValue } from "@effect/atom-react"
import { mutate, query, type HostProject as Project } from "@huntaway/client"
import type { McpServer, ProjectAgentTools as AgentTools, SeenTools, Skill } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { useRef, useState } from "react"
import { useAction } from "../../state/mutation"
import { resultError, resultValue, Select, useConfirm } from "../ui"
import { describe, McpEditor, saveServerMut, saveSkillMut, SkillEditor, ToolRow, ToolSection, type Change } from "./agentTools/parts"
import { rejectExit } from "./parts"

type DisabledKey = "disabled_skills" | "disabled_mcp_servers"
type Disabled = Pick<AgentTools, DisabledKey>

const withDisabled = (t: AgentTools, d: Disabled): AgentTools => Object.assign({}, t, d)
const disabledOf = (t: Disabled): Disabled => ({ disabled_skills: t.disabled_skills, disabled_mcp_servers: t.disabled_mcp_servers })
const toggleIn = (list: ReadonlyArray<string>, name: string, off: boolean) => (off ? [...list.filter((n) => n !== name), name] : list.filter((n) => n !== name))

export function ProjectAgentTools({ project }: { project: Project }) {
  const hostId = project.host_id
  const result = useAtomValue(query("agentTools.project", hostId, { project_id: project.id }))
  const read = resultValue(result)
  const [changed, run] = useAction()
  const [, runConfirmed] = useAction()
  const confirmed = (change: Change) => runConfirmed(change).then((e) => rejectExit(e))
  const wanted = useRef<Disabled | null>(null)
  const saving = useRef(0)
  const queue = useRef<Promise<void>>(Promise.resolve())
  const [clicked, setClicked] = useState<Disabled | null>(null)
  const [saves, setSaves] = useState(0)
  const [editSkill, setEditSkill] = useState<Skill | "new" | null>(null)
  const [editServer, setEditServer] = useState<McpServer | "new" | null>(null)
  const confirm = useConfirm()
  const err = changed.error ?? resultError(result)
  if (!read) return err ? <div className="text-xs text-red-400">{err}</div> : null
  const tools = clicked && (saves > 0 || result.waiting) ? withDisabled(read, clicked) : read
  const seen: ReadonlyArray<SeenTools> = Object.values(tools.seen)
  const lastSeen = seen
    .map((s) => s.at)
    .toSorted()
    .pop()
  const toggleOther = (key: DisabledKey, name: string, on: boolean) => {
    const set = (off: boolean) => {
      const base = saving.current > 0 && wanted.current ? wanted.current : disabledOf(tools)
      const now: Disabled = { ...base, [key]: toggleIn(base[key], name, off) }
      wanted.current = now
      setClicked(now)
    }
    set(!on)
    saving.current++
    setSaves(saving.current)
    queue.current = queue.current.then(() =>
      run(mutate("agentTools.updateProject", hostId, { project_id: project.id, patch: { [key]: wanted.current?.[key] ?? [] } })).then((exit) => {
        if (!Exit.isSuccess(exit)) set(on)
        saving.current--
        setSaves(saving.current)
      }),
    )
  }
  const globalNames = new Set([...tools.global_skills, ...tools.global_mcp_servers].map((g) => g.name))
  const sourceNames = new Map(tools.skill_sources.map((src) => [src.id, src.name]))
  const shared = (items: ReadonlyArray<Skill | McpServer>, own: ReadonlyArray<Skill | McpServer>, what: string) =>
    items.length ? (
      <SharedList
        what={what}
        items={items}
        sourceName={(i) => ("source_id" in i && i.source_id ? sourceNames.get(i.source_id) : "builtin" in i && i.builtin ? "built in" : undefined)}
        replaced={new Set(own.filter((o) => o.enabled).map((o) => o.name))}
        profileOn={(id) => !!tools.profile_switches[id]}
        override={(id) => tools.project_switches[id] ?? null}
        onChange={(id, enabled) => void run(mutate("agentTools.setSwitch", hostId, { scope: "project", scope_id: project.id, item_id: id, enabled }))}
      />
    ) : null

  return (
    <>
      <ToolSection
        title="Skills"
        addLabel="New skill"
        help="This project's own skills, kept on its host rather than in the repository. Global ones (Settings → Skills and MCP) follow the profile's default unless you switch them here. Changes apply from each thread's next message."
        items={tools.skills}
        shared={shared(tools.global_skills, tools.skills, "skills")}
        otherLabel="Skills"
        otherItems={dedupe(seen.flatMap((s) => s.skills)).filter((s) => !globalNames.has(s.name))}
        disabled={tools.disabled_skills}
        lastSeen={lastSeen}
        placeholder="pdf"
        onAdd={() => setEditSkill("new")}
        onToggleOther={(name, on) => toggleOther("disabled_skills", name, on)}
        renderRow={(s) => (
          <ToolRow
            key={s.id}
            item={s}
            onToggle={(enabled) => void run(mutate("agentTools.updateSkill", hostId, { project_id: project.id, id: s.id, skill: { enabled } }))}
            onEdit={() => setEditSkill(s)}
            onDelete={() =>
              confirm.ask({
                title: `Delete skill ${s.name}`,
                body: `Delete the skill "${s.name}"?`,
                action: "Delete skill",
                danger: true,
                onConfirm: () => confirmed(mutate("agentTools.removeSkill", hostId, { project_id: project.id, id: s.id })),
              })
            }
          />
        )}
        editor={
          editSkill && (
            <SkillEditor skill={editSkill === "new" ? null : editSkill} onSave={saveSkillMut(hostId, project.id)} onClose={() => setEditSkill(null)} />
          )
        }
      />
      <ToolSection
        title="MCP servers"
        addLabel="Add server"
        help="This project's own MCP servers, on top of the board's. Their tools ask for approval like any other, unless you allow them. Global ones follow the profile's default unless you switch them here."
        items={tools.mcp_servers}
        shared={shared(tools.global_mcp_servers, tools.mcp_servers, "MCP servers")}
        otherLabel="Servers"
        otherItems={dedupe(
          seen.flatMap((s) => s.mcp_servers.flatMap((m) => (m.name === null ? [] : [{ name: m.name, status: m.status ?? null, source: m.source ?? null }]))),
        ).filter((s) => !globalNames.has(s.name))}
        disabled={tools.disabled_mcp_servers}
        lastSeen={lastSeen}
        placeholder="claude.ai Gmail"
        detail={(s) => [s.source, s.status].filter(Boolean).join(" · ") || undefined}
        onAdd={() => setEditServer("new")}
        onToggleOther={(name, on) => toggleOther("disabled_mcp_servers", name, on)}
        renderRow={(s) => (
          <ToolRow
            key={s.id}
            item={s}
            onToggle={(enabled) => void run(mutate("agentTools.updateServer", hostId, { project_id: project.id, id: s.id, server: { enabled } }))}
            onAllowAll={(auto_allow) => void run(mutate("agentTools.updateServer", hostId, { project_id: project.id, id: s.id, server: { auto_allow } }))}
            onEdit={() => setEditServer(s)}
            onDelete={() =>
              confirm.ask({
                title: `Delete MCP server ${s.name}`,
                body: `Delete the MCP server "${s.name}"?`,
                action: "Delete server",
                danger: true,
                onConfirm: () => confirmed(mutate("agentTools.removeServer", hostId, { project_id: project.id, id: s.id })),
              })
            }
          />
        )}
        editor={
          editServer && (
            <McpEditor server={editServer === "new" ? null : editServer} onSave={saveServerMut(hostId, project.id)} onClose={() => setEditServer(null)} />
          )
        }
      />
      {err && <div className="text-xs text-red-400">{err}</div>}
      {confirm.dialog}
    </>
  )
}

function dedupe<T extends { name: string }>(items: ReadonlyArray<T>): T[] {
  const byName = new Map<string, T>()
  for (const i of items) if (!byName.has(i.name)) byName.set(i.name, i)
  return [...byName.values()]
}

function SharedList({
  what,
  items,
  sourceName,
  replaced,
  profileOn,
  override,
  onChange,
}: {
  what: string
  items: ReadonlyArray<Skill | McpServer>
  sourceName: (i: Skill | McpServer) => string | undefined
  replaced: Set<string>
  profileOn: (id: string) => boolean
  override: (id: string) => boolean | null
  onChange: (id: string, enabled: boolean | null) => void
}) {
  return (
    <div className="rounded-md border border-line/70">
      <div className="px-3 pt-2 text-[12px] text-muted">Global {what}</div>
      <div className="divide-y divide-line/70">
        {items.map((i) => {
          const o = override(i.id)
          const on = o ?? profileOn(i.id)
          const mine = replaced.has(i.name)
          return (
            <div key={i.id} className="flex items-center gap-3 px-3 py-2">
              <div className="min-w-0 flex-1">
                <div className={clsx("font-mono text-[12.5px]", (!on || mine) && "text-faint")}>{i.name}</div>
                <div className="truncate text-[11.5px] text-faint">
                  {mine ? (
                    "Replaced by this project's own, while that's on"
                  ) : (
                    <>
                      {sourceName(i) && <span className="mr-1.5 rounded bg-hover px-1 py-px text-[10.5px] text-muted">{sourceName(i)}</span>}
                      {describe(i)}
                    </>
                  )}
                </div>
              </div>
              <Select
                value={o === null ? "" : o ? "on" : "off"}
                onChange={(v) => onChange(i.id, v === "" ? null : v === "on")}
                className="h-7 shrink-0 rounded-md border border-line bg-panel px-2 text-[12px] outline-none"
              >
                <option value="">Profile default ({profileOn(i.id) ? "on" : "off"})</option>
                <option value="on">On</option>
                <option value="off">Off</option>
              </Select>
            </div>
          )
        })}
      </div>
    </div>
  )
}
