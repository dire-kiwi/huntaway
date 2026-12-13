import { useAtomValue } from "@effect/atom-react"
import { agentSuffix, canRunAgents, holdsProjects, query, type HostAgentConfig as ClaudeConfig } from "@huntaway/client"
import { Effort } from "@huntaway/contracts"
import { BUILT_IN_OUTPUT_STYLES } from "@huntaway/shared"
import { clsx } from "clsx"
import { Schema } from "effect"
import { useEffect, useId, useLayoutEffect } from "react"
import { effortOptions, inheritedModel, modelOptions, modelPlaceholder, useAgentModels } from "../../../agents"
import { useBoard } from "../../../state/board"
import { DEFAULT_TINT, previewTint } from "../../../theme"
import { profileNames, useShallow } from "../../boardHelpers"
import { ModelPicker } from "../../layout/newTask/ModelPicker"
import { Button, Help, Input, resultError, resultValue, Select } from "../../ui"

const selCls = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
const pickerClass = "h-8 min-w-0 flex-1 rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
const label = (c: ClaudeConfig | undefined): string => (c ? `${c.name}${agentSuffix(c)}` : "")
const isEffort = Schema.is(Effort)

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

export function ThreadConfigSelect({ configs, value, onChange }: { configs: ReadonlyArray<ClaudeConfig>; value: string; onChange: (id: string) => void }) {
  return (
    <Select value={value} onChange={onChange} className={selCls}>
      <option value="">Default ({label(configs[0])})</option>
      {configs.map((c) => (
        <option key={c.id} value={c.id}>
          {label(c)}
        </option>
      ))}
    </Select>
  )
}

export function AssistantModelEffort(p: {
  hostId: string
  config: ClaudeConfig | undefined
  model: string
  effort: string
  inherited: ReadonlyArray<string | null | undefined>
  onModel: (model: string) => void
  onEffort: (effort: Effort | null) => void
}) {
  const models = useAgentModels(p.hostId, p.config)
  const hostEffort = useBoard((s) => s.hostSettings[p.hostId]?.default_effort)
  return (
    <div className="mt-1.5 flex gap-2">
      <ModelPicker
        title="Assistant model"
        value={p.model}
        options={modelOptions(p.config, models)}
        placeholder={modelPlaceholder(p.config)}
        inherited={inheritedModel(p.config, models, ...p.inherited)}
        className={pickerClass}
        onChange={p.onModel}
      />
      <Select className={pickerClass} title="Assistant effort" value={p.effort} onChange={(v) => p.onEffort(isEffort(v) ? v : null)}>
        <option value="">{hostEffort ? `Default effort (${hostEffort})` : "Default effort"}</option>
        {[...new Set([...effortOptions(p.config, models, p.model), ...(p.effort ? [p.effort] : [])])].map((e) => (
          <option key={e} value={e}>
            {e} effort
          </option>
        ))}
      </Select>
    </div>
  )
}

export function AssistantHostSelect(p: {
  value: string
  onChange: (id: string) => void
  className?: string | undefined
  title?: string | undefined
  disabled?: boolean | undefined
  "aria-label"?: string | undefined
}) {
  const local = useBoard((s) => s.hosts.find((h) => h.local))
  const hosts = useBoard(useShallow((s) => s.hosts.filter((h) => !h.local && h.connected)))
  const picked = useBoard((s) => s.hosts.find((h) => h.id === p.value))
  return (
    <Select value={p.value} onChange={p.onChange} className={p.className ?? selCls} title={p.title} disabled={p.disabled} aria-label={p["aria-label"]}>
      <option value="">This host{local ? ` (${local.name})` : ""}</option>
      {hosts.map((h) => (
        <option key={h.id} value={h.id}>
          {h.name}
        </option>
      ))}
      {p.value && !hosts.some((h) => h.id === p.value) && <option value={p.value}>{picked ? `${picked.name} (offline)` : "A host that's gone"}</option>}
    </Select>
  )
}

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
  const result = useAtomValue(query("profiles.githubAccounts", hostId, undefined))
  const failed = resultError(result)
  const list = failed === null ? (resultValue(result) ?? null) : { accounts: [], error: failed }
  const accounts = list?.accounts ?? []
  const active = accounts.find((a) => a.active && a.host === "github.com") ?? accounts.find((a) => a.active)
  const missing = value && list && !accounts.some((a) => a.account === value)
  return (
    <div className="space-y-1">
      <Select value={value} onChange={onChange} className={selCls}>
        <option value="">{inherit(active?.account)}</option>
        {accounts.map((a) => (
          <option key={a.account} value={a.account}>
            {a.account}
            {a.ok ? "" : " (login not working)"}
          </option>
        ))}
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

export function AccessPicker({ own, value, onChange }: { own: string; value: ReadonlyArray<string>; onChange: (names: string[]) => void }) {
  const profiles = useBoard((s) => s.profiles)
  const all = value.includes("*")
  const names = [...new Set([...profileNames(profiles), ...value])].filter((n) => n !== own && n !== "*")
  return (
    <div className="divide-y divide-line rounded-md border border-line">
      {names.map((n) => (
        <label key={n} className={clsx("flex cursor-pointer items-center gap-2.5 px-3 py-1.5 text-[12.5px]", all && "opacity-50")}>
          <input
            type="checkbox"
            className="accent-accent"
            disabled={all}
            checked={all || value.includes(n)}
            onChange={(e) => onChange(e.target.checked ? [...value, n] : value.filter((x) => x !== n))}
          />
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

export function HostSelect({ value, onChange, projects = false }: { value: string; onChange: (id: string) => void; projects?: boolean }) {
  const hosts = useBoard(useShallow((s) => s.hosts.filter((h) => (projects ? holdsProjects(h, s.hostSettings[h.id]?.role) : canRunAgents(h)))))
  const picked = useBoard((s) => s.hosts.find((h) => h.id === value))
  return (
    <Select value={value} onChange={onChange} className={selCls}>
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

export function TintField({ value, onChange, picked }: { value: string | null; onChange: (v: string | null) => void; picked: boolean }) {
  useEffect(() => {
    if (picked) previewTint(value)
  }, [picked, value])
  useLayoutEffect(() => () => previewTint(undefined), [])
  return (
    <div className="space-y-1.5">
      <div className="flex items-center gap-1.5">
        <span className="text-xs font-medium text-muted">Theme tint</span>
        <Help label="Theme tint">The board takes on this colour&apos;s hue while this profile is the one in the sidebar, in every browser.</Help>
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <label className="flex items-center gap-2 text-[12.5px] text-fg">
          <input
            type="color"
            aria-label="Tint colour"
            value={value ?? DEFAULT_TINT}
            onChange={(e) => onChange(e.target.value)}
            className="h-7 w-10 cursor-pointer rounded-md border border-line bg-panel p-0.5"
          />
          <span className="font-mono text-[12px]">{value ?? "Stock theme"}</span>
        </label>
        <Button size="sm" disabled={!value} onClick={() => onChange(null)}>
          Reset to stock theme
        </Button>
      </div>
    </div>
  )
}
