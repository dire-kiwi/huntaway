import { useAtomValue } from "@effect/atom-react"
import { query, type HostProject as Project } from "@huntaway/client"
import type { ProjectAgentTools as AgentTools } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Check, Plus } from "lucide-react"
import { useState } from "react"
import { Input, resultError, resultValue } from "../ui"

const sorted = (l: string[]) => [...new Set(l)].toSorted((a, b) => a.localeCompare(b))
const toggle = (list: ReadonlyArray<string>, name: string) => (list.includes(name) ? list.filter((x) => x !== name) : [...list, name])

export function stepToolChoices(t: AgentTools, configId: string | null): { skills: string[]; servers: string[] } {
  const on = (id: string) => t.project_switches[id] ?? t.profile_switches[id] ?? false
  const seen = t.seen[configId ?? ""] ?? t.seen[""]
  const pick = <T extends { id: string; name: string; enabled: boolean }>(
    own: ReadonlyArray<T>,
    global: ReadonlyArray<T>,
    extra: string[],
    off: ReadonlyArray<string>,
  ) =>
    sorted(
      [...own.filter((s) => s.enabled).map((s) => s.name), ...global.filter((s) => s.enabled && on(s.id)).map((s) => s.name), ...extra].filter(
        (n) => !off.includes(n),
      ),
    )
  return {
    skills: pick(
      t.skills,
      t.global_skills,
      (seen?.skills ?? []).map((s) => s.name),
      t.disabled_skills,
    ),
    servers: pick(
      t.mcp_servers,
      t.global_mcp_servers,
      (seen?.mcp_servers ?? []).flatMap((s) => (s.name === null ? [] : [s.name])),
      t.disabled_mcp_servers,
    ),
  }
}

export function AgentStepTools({
  project,
  configId,
  skills,
  disabled,
  onChange,
}: {
  project: Project
  configId: string | null
  skills: ReadonlyArray<string>
  disabled: ReadonlyArray<string>
  onChange: (patch: { skills?: string[]; disabled_mcp_servers?: string[] }) => void
}) {
  const result = useAtomValue(query("agentTools.project", project.host_id, { project_id: project.id }))
  const tools = resultValue(result)
  const failed = !tools && resultError(result) !== null
  const [adding, setAdding] = useState("")
  const choices = tools ? stepToolChoices(tools, configId) : { skills: [], servers: [] }
  const skillNames = [...choices.skills, ...skills.filter((s) => !choices.skills.includes(s))]
  const serverNames = [...choices.servers, ...disabled.filter((s) => !choices.servers.includes(s))]
  const add = () => {
    const name = adding.trim().replace(/^[/$]+/, "")
    if (name && !skills.includes(name)) onChange({ skills: [...skills, name] })
    setAdding("")
  }
  return (
    <>
      <div className="space-y-1.5" data-testid="step-skills">
        <span className="block text-xs font-medium text-muted">Skills</span>
        <div className="flex flex-wrap gap-1">
          {skillNames.map((s) => (
            <Chip key={s} on={skills.includes(s)} onClick={() => onChange({ skills: toggle(skills, s) })}>
              /{s}
            </Chip>
          ))}
          <div className="flex items-center">
            <Input
              className="h-6 w-28 text-[11.5px]"
              value={adding}
              placeholder="Another skill"
              onChange={(e) => setAdding(e.target.value)}
              onKeyDown={(e) => {
                if (e.key !== "Enter") return
                e.preventDefault()
                add()
              }}
              onBlur={add}
            />
            {adding.trim() && <Plus size={12} className="-ml-5 text-faint" />}
          </div>
        </div>
        <p className="text-[11.5px] text-faint">
          {tools && !choices.skills.length ? "The project's agents have no skills from the board yet. " : ""}
          It's asked to use the ones picked, as a message naming them asks a thread's agent.
        </p>
      </div>
      <div className="space-y-1.5" data-testid="step-mcp-servers">
        <span className="block text-xs font-medium text-muted">MCP servers</span>
        {serverNames.length ? (
          <div className="flex flex-wrap gap-1">
            {serverNames.map((s) => (
              <Chip key={s} on={!disabled.includes(s)} strike onClick={() => onChange({ disabled_mcp_servers: toggle(disabled, s) })}>
                {s}
              </Chip>
            ))}
          </div>
        ) : (
          <p className="text-[11.5px] text-faint">{failed ? "Couldn't read the project's MCP servers." : tools ? "The project's agents have none." : "…"}</p>
        )}
        {serverNames.length > 0 && (
          <p className="text-[11.5px] text-faint">It has the project's servers, as its threads do: click one to turn it off for this step.</p>
        )}
      </div>
    </>
  )
}

function Chip({ on, strike, onClick, children }: { on: boolean; strike?: boolean; onClick: () => void; children: string | string[] }) {
  return (
    <button
      type="button"
      aria-pressed={on}
      onClick={onClick}
      className={clsx(
        "flex h-6 items-center gap-1 rounded-full border px-2 font-mono text-[11.5px]",
        on ? "border-accent/50 bg-accent/15 text-fg" : "border-line text-faint hover:text-muted",
        !on && strike && "line-through decoration-faint/60",
      )}
    >
      {on && <Check size={11} />}
      {children}
    </button>
  )
}
