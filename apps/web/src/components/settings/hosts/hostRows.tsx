import { useAtomValue } from "@effect/atom-react"
import { EFFORTS, MODEL_ALIASES, mutate, PERMISSION_MODES, query } from "@huntaway/client"
import { HostEffort, ImageGenerator, PermissionMode, type Host, type HostSettingsPatch, type SyncEntry, type TerminalTool } from "@huntaway/contracts"
import { Effect, Exit, Schema } from "effect"
import { Atom, type AtomRegistry } from "effect/reactivity"
import { Plus, Trash2 } from "lucide-react"
import { useState } from "react"
import { useBoard } from "../../../state/board"
import { useAction, useMutation } from "../../../state/mutation"
import { Button, Field, IconButton, Input, localeString, resultError, resultValue, Select, Toggle, toJson, useDraft } from "../../ui"

const selCls = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
const isEffort = Schema.is(HostEffort)
const isMode = Schema.is(PermissionMode)
const isImageGenerator = Schema.is(ImageGenerator)

export function AgentDefaultsRow({ host, showName }: { host: Pick<Host, "id" | "name">; showName: boolean }) {
  const settings = useBoard((s) => s.hostSettings[host.id])
  const [typing, setTyping] = useState(false)
  const [{ error: err }, updateSettings] = useMutation("host.updateSettings")
  const save = (patch: HostSettingsPatch): void => void updateSettings(host.id, { patch })
  if (!settings) return null
  const custom = typing || (!!settings.default_model && !MODEL_ALIASES.includes(settings.default_model))
  return (
    <div className="rounded-xl border border-line px-4 py-3">
      {showName && <div className="mb-2 text-[12.5px] font-medium">{host.name}</div>}
      <div className="grid grid-cols-2 gap-3">
        <Field label="Model">
          {custom ? (
            <Input
              key={settings.default_model ?? ""}
              autoFocus={typing}
              defaultValue={settings.default_model ?? ""}
              placeholder="model id, e.g. claude-opus-5-5"
              className="font-mono text-[12px]"
              onBlur={(e) => {
                const v = e.target.value.trim()
                setTyping(false)
                if (v !== (settings.default_model ?? "")) save({ default_model: v || null })
              }}
              onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            />
          ) : (
            <Select
              className={selCls}
              value={settings.default_model ?? ""}
              onChange={(v) => (v === "__custom" ? setTyping(true) : save({ default_model: v || null }))}
            >
              <option value="">Claude&apos;s default</option>
              {MODEL_ALIASES.map((m) => (
                <option key={m} value={m}>
                  {m.charAt(0).toUpperCase() + m.slice(1)} (latest)
                </option>
              ))}
              <option value="__custom">Specific model…</option>
            </Select>
          )}
        </Field>
        <Field label="Effort">
          <Select className={selCls} value={settings.default_effort ?? ""} onChange={(v) => save({ default_effort: isEffort(v) ? v : null })}>
            <option value="">Claude&apos;s default</option>
            {EFFORTS.map((e) => (
              <option key={e} value={e}>
                {e}
              </option>
            ))}
          </Select>
        </Field>
        <Field label="Permission mode">
          <Select
            className={selCls}
            value={settings.default_permission_mode ?? ""}
            title="For threads whose project doesn't pick a mode"
            onChange={(v) => save({ default_permission_mode: isMode(v) ? v : null })}
          >
            <option value="">Ask (default)</option>
            {PERMISSION_MODES.filter((m) => m.id !== "default").map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </Select>
        </Field>
        <Field label="Image generator">
          <Select
            className={selCls}
            value={settings.image_generator ?? ""}
            title="Which backend the images MCP server uses by default"
            onChange={(v) => save({ image_generator: isImageGenerator(v) ? v : null })}
          >
            <option value="">Automatic</option>
            <option value="antigravity">Antigravity</option>
            <option value="gpt_image">GPT Image (Codex)</option>
          </Select>
        </Field>
      </div>
      {err && <div className="mt-2 text-xs text-red-400">{err}</div>}
    </div>
  )
}

const decoded = (part: string): string => {
  try {
    return decodeURIComponent(part)
  } catch {
    return part
  }
}

export function syncLabel(name: string): string {
  const parts = name.split("/")
  const words = (parts.at(-1) ?? "").replaceAll("_", " ")
  if (parts[0] === "profile" && parts.length === 3)
    return parts[2] === "exists" ? `${decoded(parts[1] ?? "")}: on this board` : `${decoded(parts[1] ?? "")}: ${words}`
  if (parts[0] === "config" && parts.length === 3) return `${decoded(parts[1] ?? "")} config: ${words}`
  if (parts[0] === "skill" && parts.length === 2) return `Skill ${decoded(parts[1] ?? "")}`
  if (parts[0] === "mcp_server" && parts.length === 2) return `MCP server ${decoded(parts[1] ?? "")}`
  if (parts[0] === "skill_source" && parts.length === 2) return `Skill source ${decoded(parts[1] ?? "").split("|")[0] ?? ""}`
  return words.charAt(0).toUpperCase() + words.slice(1)
}

export function syncValue(v: unknown): string {
  if (v === null || v === undefined || v === "") return "not set"
  if (v === true) return "on"
  if (v === false) return "off"
  const text = Array.isArray(v) && v.every((x) => typeof x === "string") ? (v.length ? v.join(", ") : "none") : typeof v === "string" ? v : toJson(v)
  return text.length > 80 ? `${text.slice(0, 77)}…` : text
}

export function SettingsSyncRow({ host }: { host: Host }) {
  const result = useAtomValue(query("settingsSync.get", host.id, undefined))
  const [action, run] = useAction()
  const err = action.error ?? resultError(result)
  const hosts = useBoard((s) => s.hosts)
  const change = <A, E>(effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) =>
    void run(Effect.andThen(effect, Atom.getResult(query("settingsSync.get", host.id, undefined), { suspendOnWaiting: true }).pipe(Effect.ignore)))
  const sync = resultValue(result)
  if (!sync) return err ? <div className="text-xs text-red-400">{err}</div> : null
  const hostName = (id: string) => hosts.find((h) => h.id === id)?.name ?? "another host"
  const lost = sync.entries.filter((e) => e.lost.length)
  const resolve = (e: SyncEntry, value?: unknown) =>
    change(mutate("settingsSync.resolve", host.id, value === undefined ? { name: e.name } : { name: e.name, value }))
  return (
    <div className="rounded-xl border border-line px-4 py-3">
      <Toggle
        checked={sync.enabled}
        onChange={(on) => change(mutate("host.updateSettings", host.id, { patch: { settings_sync: on } }))}
        label="Sync this host's settings"
      />
      <p className="mt-1 text-[12px] text-faint">
        {sync.enabled
          ? "A setting changed here goes to the other hosts, and theirs come here. If two hosts change the same setting while one is disconnected, the later change wins and the other value is listed below."
          : "Off: this host keeps its own settings while the rest of the board shares theirs. Turned on again, it takes the board's values where they differ, and its own are listed here to use instead."}
      </p>
      {sync.enabled && lost.length > 0 && (
        <div className="mt-3 space-y-2" data-testid="sync-lost">
          <div className="text-[12.5px] font-medium">Overwritten values</div>
          {lost.map((e) => (
            <div key={e.name} className="rounded-lg border border-line px-3 py-2 text-[12.5px]">
              <div className="flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <span className="font-medium">{syncLabel(e.name)}</span>
                  <span className="text-muted">
                    {" "}
                    is <span className="font-mono text-[12px] text-fg">{syncValue(e.value)}</span>, set on {hostName(e.changed_by)}
                  </span>
                </div>
                <Button disabled={action.busy} onClick={() => resolve(e)} title="Keep the value it has, and drop the others">
                  Keep
                </Button>
              </div>
              {e.lost.map((l) => (
                <div key={`${l.by} ${l.at}`} className="mt-1.5 flex items-center justify-between gap-3 text-muted">
                  <div className="min-w-0 truncate" title={typeof l.value === "string" ? l.value : toJson(l.value)}>
                    {hostName(l.by)} had <span className="font-mono text-[12px] text-fg">{syncValue(l.value)}</span>
                    {l.at ? ` (${localeString(l.at)})` : " (from before it synced)"}
                  </div>
                  <Button disabled={action.busy} onClick={() => resolve(e, l.value)}>
                    Use this
                  </Button>
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
      {err && <div className="mt-2 text-xs text-red-400">{err}</div>}
    </div>
  )
}

export function SocksProxyRow({ host }: { host: { readonly id: string } }) {
  const saved = useBoard((s) => s.hostSettings[host.id]?.socks_proxy)
  const { draft, setDraft } = useDraft(saved ?? "")
  const [{ busy, error }, updateSettings] = useMutation("host.updateSettings")
  if (saved === undefined) return null
  const changed = draft.trim() !== (saved ?? "")
  const save = () =>
    void updateSettings(host.id, { patch: { socks_proxy: draft.trim() || null } }).then((e) => Exit.isSuccess(e) && setDraft(e.value.socks_proxy ?? ""))
  return (
    <section>
      <h2 className="mb-1 text-[13px] font-semibold">SOCKS proxy</h2>
      <p className="mb-3 text-[12.5px] text-muted">
        For previews only reachable through a VPN or an SSH tunnel (<code>ssh -D 1080 host</code>): this host checks them, and its tasks&apos; browser opens
        every page, through it. Pages on this machine don&apos;t go through it.
      </p>
      <div className="space-y-2 rounded-xl border border-line px-4 py-3">
        <div className="flex items-center gap-2">
          <Input
            aria-label="SOCKS proxy"
            spellCheck={false}
            className="font-mono text-[12px]"
            value={draft}
            placeholder="socks5://127.0.0.1:1080"
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && changed && save()}
          />
          {changed && (
            <Button size="sm" disabled={busy} onClick={save}>
              Save
            </Button>
          )}
        </div>
        {error && <div className="text-xs text-red-400">{error}</div>}
      </div>
    </section>
  )
}

const NO_TOOLS: readonly TerminalTool[] = []

export function TerminalToolsRow({ host }: { host: { readonly id: string } }) {
  const saved = useBoard((s) => s.hostSettings[host.id]?.terminal_tools) ?? NO_TOOLS
  const loaded = useBoard((s) => !!s.hostSettings[host.id])
  const [draft, setDraft] = useState<readonly TerminalTool[] | null>(null)
  const [{ busy, error }, updateSettings] = useMutation("host.updateSettings")
  const [cancelled, setCancelled] = useState(false)
  const rows = draft ?? saved
  const edit = (i: number, b: Partial<TerminalTool>) =>
    setDraft(rows.map((t, j) => (j === i ? { id: t.id, name: b.name ?? t.name, command: b.command ?? t.command } : t)))
  const save = () => {
    setCancelled(false)
    const terminal_tools = rows.map((t) => ({ id: t.id, name: t.name.trim(), command: t.command.trim() })).filter((t) => t.name || t.command)
    void updateSettings(host.id, { patch: { terminal_tools } }).then((e) => Exit.isSuccess(e) && setDraft(null))
  }
  if (!loaded) return null
  return (
    <div className="space-y-2 rounded-xl border border-line px-4 py-3">
      {rows.length === 0 && <div className="text-[12.5px] text-faint">No tools yet.</div>}
      {rows.map((t, i) => (
        <div key={t.id || `new-${i}`} className="flex items-center gap-2">
          <div className="w-36 shrink-0">
            <Input value={t.name} placeholder="Name, e.g. git" onChange={(e) => edit(i, { name: e.target.value })} />
          </div>
          <div className="min-w-0 flex-1">
            <Input
              value={t.command}
              placeholder="Command, e.g. lazygit or ~/bin/review.sh"
              className="font-mono text-[12px]"
              onChange={(e) => edit(i, { command: e.target.value })}
              onKeyDown={(e) => e.key === "Enter" && draft && save()}
            />
          </div>
          <IconButton title="Remove" onClick={() => setDraft(rows.filter((_, j) => j !== i))}>
            <Trash2 size={13} />
          </IconButton>
        </div>
      ))}
      <div className="flex items-center gap-2 pt-1">
        <Button size="sm" variant="ghost" onClick={() => setDraft([...rows, { id: "", name: "", command: "" }])}>
          <Plus size={13} /> Add tool
        </Button>
        {draft && (
          <>
            <Button size="sm" variant="ghost" className="ml-auto" onClick={() => (setDraft(null), setCancelled(true))}>
              Cancel
            </Button>
            <Button size="sm" variant="primary" disabled={busy} onClick={save}>
              Save
            </Button>
          </>
        )}
      </div>
      {!cancelled && error && <div className="text-xs text-red-400">{error}</div>}
    </div>
  )
}
