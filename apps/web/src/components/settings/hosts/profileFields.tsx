import { useAtomValue } from "@effect/atom-react"
import { agentSuffix, canRunAgents, holdsProjects, type HostAgentConfig as ClaudeConfig, query } from "@huntaway/client"
import { Effort } from "@huntaway/contracts"
import { BUILT_IN_OUTPUT_STYLES } from "@huntaway/shared"
import { Schema } from "effect"
import { clsx } from "clsx"
import { useId } from "react"
import { profileNames, useShallow } from "../../boardHelpers"
import { effortOptions, inheritedModel, modelOptions, modelPlaceholder, useAgentModels } from "../../../agents"
import { useBoard } from "../../../state/board"
import { ModelPicker } from "../../layout/newTask/ModelPicker"
import { Input, resultError, resultValue, Select } from "../../ui"

// The fields of a profile's form (docs/plan/09-frontend.md). gh's accounts are 6.11's `profiles.githubAccounts`.

const label = (c: ClaudeConfig | undefined): string => (c ? `${c.name}${agentSuffix(c)}` : "")

/**
 * HE-111: an output style for Claude agents, suggesting Claude Code's built-in ones; any other name (a user's, a
 * project's or a plugin's style) is taken as typed.
 */
export function OutputStyleInput({ value, placeholder, onChange }: { value: string; placeholder: string; onChange: (style: string) => void }) {
  const list = useId()
  return (
    <>
      <Input value={value} placeholder={placeholder} list={list} spellCheck={false} onChange={(e) => onChange(e.target.value)} />
      <datalist id={list}>
        {BUILT_IN_OUTPUT_STYLES.map((s) => (
          <option key={s.name} value={s.name}>
            {s.description}
          </option>
        ))}
      </datalist>
    </>
  )
}

/** One of a profile's configs for its assistant or its threads, or "" for its default (the first). */
export function ThreadConfigSelect({ configs, value, onChange }: { configs: ReadonlyArray<ClaudeConfig>; value: string; onChange: (id: string) => void }) {
  return (
    <Select value={value} onChange={onChange} className="h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none">
      <option value="">Default ({label(configs[0])})</option>
      {configs.map((c) => (
        <option key={c.id} value={c.id}>
          {label(c)}
        </option>
      ))}
    </Select>
  )
}

const isEffort = Schema.is(Effort)
const pickerClass = "h-8 min-w-0 flex-1 rounded-md border border-line bg-panel px-2 text-[13px] outline-none"

/**
 * HE-162: the model and effort the assistant and its routines start a conversation with, from those its config's agent
 * offers (Claude's aliases, or a Codex or ACP config's models); "" for the defaults.
 */
export function AssistantModelEffort({
  hostId,
  config,
  model,
  effort,
  inherited,
  onModel,
  onEffort,
}: {
  hostId: string
  /** The config the assistant starts with (the profile's pick, else its first). */
  config: ClaudeConfig | undefined
  model: string
  effort: string
  /** The profile's and the host's default models, which the assistant takes when it has none. */
  inherited: ReadonlyArray<string | null | undefined>
  onModel: (model: string) => void
  onEffort: (effort: Effort | null) => void
}) {
  const models = useAgentModels(hostId, config)
  const hostEffort = useBoard((s) => s.hostSettings[hostId]?.default_effort)
  return (
    <div className="mt-1.5 flex gap-2">
      <ModelPicker
        title="Assistant model"
        value={model}
        options={modelOptions(config, models)}
        placeholder={modelPlaceholder(config)}
        inherited={inheritedModel(config, models, ...inherited)}
        className={pickerClass}
        onChange={onModel}
      />
      <Select className={pickerClass} title="Assistant effort" value={effort} onChange={(v) => onEffort(isEffort(v) ? v : null)}>
        <option value="">{hostEffort ? `Default effort (${hostEffort})` : "Default effort"}</option>
        {[...new Set([...effortOptions(config, models, model), ...(effort ? [effort] : [])])].map((e) => (
          <option key={e} value={e}>
            {e} effort
          </option>
        ))}
      </Select>
    </div>
  )
}

/** This board's host, or a linked host with assistants, for a profile's assistant to run on. */
export function AssistantHostSelect({
  value,
  onChange,
  className = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none",
  title,
  disabled,
  "aria-label": ariaLabel,
}: {
  value: string
  onChange: (id: string) => void
  className?: string | undefined
  title?: string | undefined
  disabled?: boolean | undefined
  "aria-label"?: string | undefined
}) {
  const local = useBoard((s) => s.hosts.find((h) => h.local))
  const hosts = useBoard(useShallow((s) => s.hosts.filter((h) => !h.local && h.connected)))
  const picked = useBoard((s) => s.hosts.find((h) => h.id === value))
  return (
    <Select value={value} onChange={onChange} className={className} title={title} disabled={disabled} aria-label={ariaLabel}>
      <option value="">This host{local ? ` (${local.name})` : ""}</option>
      {hosts.map((h) => (
        <option key={h.id} value={h.id}>
          {h.name}
        </option>
      ))}
      {value && !hosts.some((h) => h.id === value) && <option value={value}>{picked ? `${picked.name} (offline)` : "A host that's gone"}</option>}
    </Select>
  )
}

/** A GitHub account gh is signed in to on a host, or "" for the default (`inherit`, given gh's active account there). */
export function GithubAccountSelect({
  hostId,
  value,
  onChange,
  inherit,
}: {
  hostId: string
  value: string
  onChange: (account: string) => void
  inherit: (active: string | undefined) => string
}) {
  // The accounts gh is signed in to on the host, or why they couldn't be listed.
  const result = useAtomValue(query("profiles.githubAccounts", hostId, undefined))
  const failed = resultError(result)
  const list = failed === null ? (resultValue(result) ?? null) : { accounts: [], error: failed }
  const accounts = list?.accounts ?? []
  // gh's active account on github.com, or the only host's.
  const active = accounts.find((a) => a.active && a.host === "github.com") ?? accounts.find((a) => a.active)
  const missing = value && list && !accounts.some((a) => a.account === value)
  return (
    <div className="space-y-1">
      <Select value={value} onChange={onChange} className="h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none">
        <option value="">{inherit(active?.account)}</option>
        {accounts.map((a) => (
          <option key={a.account} value={a.account}>
            {a.account}
            {a.ok ? "" : " (login not working)"}
          </option>
        ))}
        {/* Saved before, but gh isn't signed in to it (any more). */}
        {(missing || (value && !list)) && (
          <option value={value}>
            {value}
            {missing ? " (not signed in to gh)" : ""}
          </option>
        )}
      </Select>
      {list?.error && <div className="text-[11.5px] text-faint">Couldn't list gh's accounts: {list.error}</div>}
      {list && !list.error && accounts.length === 0 && (
        <div className="text-[11.5px] text-faint">gh isn't signed in to any accounts on this host (gh auth login).</div>
      )}
    </div>
  )
}

/** Which other profiles' agents may use a profile's board: by name, or `*` for all. */
export function AccessPicker({ own, value, onChange }: { own: string; value: ReadonlyArray<string>; onChange: (names: string[]) => void }) {
  const profiles = useBoard((s) => s.profiles)
  const all = value.includes("*")
  // Names saved earlier stay listed even if no host has that profile now.
  const names = [...new Set([...profileNames(profiles), ...value])].filter((n) => n !== own && n !== "*")
  const toggle = (n: string, on: boolean): void => onChange(on ? [...value, n] : value.filter((x) => x !== n))
  return (
    <div className="divide-y divide-line rounded-md border border-line">
      {names.map((n) => (
        <label key={n} className={clsx("flex cursor-pointer items-center gap-2.5 px-3 py-1.5 text-[12.5px]", all && "opacity-50")}>
          <input type="checkbox" className="accent-accent" disabled={all} checked={all || value.includes(n)} onChange={(e) => toggle(n, e.target.checked)} />
          {n}
        </label>
      ))}
      <label className="flex cursor-pointer items-center gap-2.5 px-3 py-1.5 text-[12.5px]">
        <input type="checkbox" className="accent-accent" checked={all} onChange={(e) => onChange(e.target.checked ? ["*"] : [])} />
        <span className="text-muted">Every profile, including ones added later</span>
      </label>
    </div>
  )
}

/** Hosts that can take agent work; with `projects`, those that hold projects (not for access only). */
export function HostSelect({ value, onChange, projects = false }: { value: string; onChange: (id: string) => void; projects?: boolean }) {
  const hosts = useBoard(useShallow((s) => s.hosts.filter((h) => (projects ? holdsProjects(h, s.hostSettings[h.id]?.role) : canRunAgents(h)))))
  const picked = useBoard((s) => s.hosts.find((h) => h.id === value))
  return (
    <Select value={value} onChange={onChange} className="h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none">
      {hosts.map((h) => (
        <option key={h.id} value={h.id}>
          {h.name}
          {h.local ? " (this host)" : ""}
        </option>
      ))}
      {value && picked && !hosts.some((h) => h.id === value) && <option value={value}>{`${picked.name} (offline)`}</option>}
    </Select>
  )
}
