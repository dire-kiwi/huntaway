import { useAtomValue } from "@effect/atom-react"
import { experimentsAtom, mutate, query, tokenAtom } from "@huntaway/client"
import { EXPERIMENTS, type Device, type ExperimentId, type Pairing, type SpeechModel } from "@huntaway/contracts"
import { clsx } from "clsx"
import { DateTime, type Effect } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import { Check, KeyRound, Loader2, Plus, Smartphone } from "lucide-react"
import { useMemo, useState } from "react"
import { DEFAULT_SHORTCUTS, FIXED_SHORTCUTS, isShortcutKey, saveShortcut, shortcutTaken, SHORTCUTS, useShortcutKeys, type ShortcutId } from "../../shortcuts"
import { cannotRecord } from "../../speech/recorder"
import { useBoard } from "../../state/board"
import { useNow } from "../../state/clock"
import { useAction, useMutation } from "../../state/mutation"
import { profileNames } from "../boardHelpers"
import { PluginFrame } from "../plugins/PluginFrame"
import { usePlugins } from "../plugins/usePlugins"
import { unavailableNote, useAssistantHome } from "../task/assistant"
import { DICTATION_KEYS } from "../task/Dictation"
import { GoogleCard } from "../task/GoogleCard"
import { Button, Field, Input, Kbd, Loading, resultError, resultValue, timeAgo, ToggleField, useConfirm } from "../ui"
import { AddHostModal, HostRow, JoinModal, NearbyHosts, ScratchHostRow } from "./hosts/HostRow"
import { ErrBox, Group, PanelHeading } from "./parts"
import { useHostInfo } from "./Server"

export function HostsPanel() {
  const hosts = useBoard((s) => s.hosts)
  const [adding, setAdding] = useState<false | { url?: string | undefined }>(false)
  const [joining, setJoining] = useState(false)
  return (
    <section>
      <PanelHeading
        title="Hosts"
        description="The machines whose projects and agents this board shows."
        help={
          <>
            <span className="block">Each host keeps its own projects, tasks and agent threads. Any other board linked to a host sees the same data.</span>
            <span className="block">
              <i>Configure</i> opens a host&apos;s page: its agent defaults, agent configs, profiles, terminal tools and server.
            </span>
          </>
        }
      >
        <Button size="sm" variant="ghost" onClick={() => setJoining(true)}>
          <KeyRound size={13} /> Connect from elsewhere
        </Button>
        <Button size="sm" onClick={() => setAdding({})}>
          <Plus size={13} /> Add host
        </Button>
      </PanelHeading>
      <div className="mt-5 space-y-2">
        {hosts.map((h) => (
          <HostRow key={h.id} host={h} />
        ))}
        <NearbyHosts onLink={(url) => setAdding({ url })} />
        <ScratchHostRow />
      </div>
      {adding && <AddHostModal url={adding.url} onClose={() => setAdding(false)} />}
      {joining && <JoinModal onClose={() => setJoining(false)} />}
    </section>
  )
}

export function AssistantsPanel() {
  const profiles = useBoard((s) => s.profiles)
  const names = useMemo(() => profileNames(profiles), [profiles])
  if (!names.length) return null
  return (
    <section>
      <PanelHeading title="Assistant" description="What each profile's assistant reaches beyond the board: its Google account (Gmail, Calendar and Drive)." />
      <div className="mt-5 space-y-3">
        {names.map((name) => (
          <AssistantCard key={name} profile={name} />
        ))}
      </div>
    </section>
  )
}

function AssistantCard({ profile }: { profile: string }) {
  const home = useAssistantHome(profile)
  const host = useBoard((s) => s.hosts.find((h) => h.id === home?.hostId))
  const boardHost = useBoard((s) => s.hosts.find((h) => h.local))
  if (!home) return null
  return (
    <div role="group" aria-label={`${profile}'s assistant`} className="rounded-xl border border-line">
      <div className="border-b border-line px-4 py-2.5 text-[13px] font-medium">
        {profile}
        {host && !host.local && <span className="font-normal text-faint"> · on {host.name}</span>}
      </div>
      <div className="space-y-5 p-4">
        {host && !host.local && (
          <div className="text-[12.5px] text-muted">
            {host.uplink
              ? `Its agents can use ${boardHost?.name ?? "this board"}'s projects and tasks, with the access their profile has here.`
              : `Its agents can't use ${boardHost?.name ?? "this board"}'s projects and tasks. Let them in Settings → Hosts (${host.name}).`}
          </div>
        )}
        {home.unavailable || !home.profileId ? (
          <div className="text-[12.5px] text-muted">{unavailableNote(profile, host?.name ?? "its host", home.unavailable ?? "no_profile")}</div>
        ) : (
          <div>
            <h3 className="mb-2 text-[11px] font-semibold tracking-wide text-faint uppercase">Google</h3>
            <GoogleCard hostId={home.hostId} profileId={home.profileId} />
          </div>
        )}
      </div>
    </div>
  )
}

export function PluginsPanel() {
  const host = useBoard((s) => s.localHostId)
  const plugins = usePlugins(host)
  return (
    <section>
      <PanelHeading
        title="Plugins"
        description="What this host's plugins add to the board."
        help="A plugin can add a page to the sidebar, an MCP server for agents, and a section of settings of its own, shown here. A project turns a plugin's MCP server off in its Skills and MCP settings."
      />
      <div className="mt-5 space-y-4">
        {plugins.length === 0 && <p className="text-[12.5px] text-muted">This host runs no plugins.</p>}
        {plugins.map((p) => (
          <div key={p.id} className="space-y-2 rounded-xl border border-line p-4 text-[12.5px] text-muted">
            <div className="flex items-baseline gap-2">
              <span className="text-[13px] font-medium text-fg">{p.name}</span>
              <span className="font-mono text-[11.5px] text-faint">
                {p.id} {p.version}
              </span>
            </div>
            {p.description && <p>{p.description}</p>}
            {p.mcp && (
              <p>
                Agents get its MCP server, <span className="font-mono">{`mcp__${p.id}`}</span>
                {p.mcp.tools.length > 0 && `: ${p.mcp.tools.join(", ")}`}.
              </p>
            )}
            {p.error !== null && <p className="text-red-400">{`It isn't running: ${p.error}`}</p>}
            {host && p.error === null && p.settings && (
              <div className="pt-1">
                <PluginFrame host={host} plugin={p.id} slot="settings" />
              </div>
            )}
          </div>
        ))}
      </div>
    </section>
  )
}

export function ExperimentsPanel() {
  const host = useBoard((s) => s.localHostId)
  const on = useAtomValue(experimentsAtom)
  const [{ error }, updateSettings] = useMutation("host.updateSettings")
  const [saving, setSaving] = useState<ReadonlyArray<ExperimentId> | null>(null)
  const shown = saving ?? on
  const set = (id: ExperimentId, value: boolean): void => {
    if (!host) return
    const next = value ? [...shown.filter((e) => e !== id), id] : shown.filter((e) => e !== id)
    setSaving(next)
    void updateSettings(host, { patch: { experiments: next } }).then(() => setSaving(null))
  }
  return (
    <section>
      <PanelHeading
        title="Experiments"
        description="Features that are still being tried, each off until you switch it on, for the whole board. They may change or go away."
      />
      <div className="mt-5 space-y-4">
        {EXPERIMENTS.map((e) => (
          <ToggleField key={e.id} checked={shown.includes(e.id)} onChange={(v) => set(e.id, v)} label={e.name} help={e.description} />
        ))}
        {error && <p className="text-[12.5px] text-red-400">{error}</p>}
      </div>
    </section>
  )
}

export function ShortcutsPanel() {
  const keys = useShortcutKeys()
  const [picking, setPicking] = useState<ShortcutId | null>(null)
  const [problem, setProblem] = useState<{ id: ShortcutId; text: string } | null>(null)
  const pick = (id: ShortcutId | null) => {
    setPicking(id)
    setProblem(null)
  }
  const save = (id: ShortcutId, key: string | null) => {
    const taken = shortcutTaken(keys, id, key ?? DEFAULT_SHORTCUTS[id])
    if (taken) return setProblem({ id, text: `${key ?? DEFAULT_SHORTCUTS[id]} is “${taken}” here` })
    saveShortcut(id, key)
    pick(null)
  }
  const groups = [...new Set(["Anywhere", ...SHORTCUTS.map((s) => s.group), ...FIXED_SHORTCUTS.map((s) => s.group)])]
  return (
    <section>
      <PanelHeading
        title="Keyboard shortcuts"
        description="The keys the board takes when you're not typing in a field."
        help="Click one that can change, then press its new key (Esc leaves it as it is). The changes are kept in this browser."
      />
      <div className="mt-5 space-y-4 rounded-xl border border-line p-4 text-[12.5px] text-muted">
        {groups.map((group) => (
          <div key={group} className="space-y-1.5">
            <div className="text-[12px] font-medium text-fg">{group}</div>
            {SHORTCUTS.filter((s) => s.group === group).map((s) => (
              <div key={s.id} className="flex min-h-6 items-center gap-2">
                <span className="min-w-0 flex-1">{s.label}</span>
                {problem?.id === s.id && <span className="text-amber-200">{problem.text}</span>}
                {keys[s.id] !== DEFAULT_SHORTCUTS[s.id] && picking !== s.id && (
                  <button type="button" className="text-faint hover:text-fg" aria-label={`Reset ${s.label}`} onClick={() => save(s.id, null)}>
                    Reset to <Kbd>{DEFAULT_SHORTCUTS[s.id]}</Kbd>
                  </button>
                )}
                <button
                  type="button"
                  aria-label={`${s.label} (${group}): ${keys[s.id]}. Change`}
                  title="Change"
                  className="rounded-md border border-line px-1.5 py-0.5 hover:border-line-strong focus:border-accent/50 focus:outline-none"
                  onClick={(e) => {
                    e.currentTarget.focus()
                    pick(s.id)
                  }}
                  onBlur={() => picking === s.id && pick(null)}
                  onKeyDown={(e) => {
                    if (picking !== s.id) return
                    if (e.key === "Tab" || e.ctrlKey || e.metaKey || e.altKey || ["Shift", "Control", "Alt", "Meta"].includes(e.key)) return
                    e.preventDefault()
                    e.stopPropagation()
                    if (e.key === "Escape") return pick(null)
                    if (!isShortcutKey(e.key)) return setProblem({ id: s.id, text: "Press a letter or symbol" })
                    save(s.id, e.key)
                  }}
                >
                  {picking === s.id ? <span className="text-[11px] text-fg">Press a key…</span> : <Kbd>{keys[s.id]}</Kbd>}
                </button>
              </div>
            ))}
            {FIXED_SHORTCUTS.filter((s) => s.group === group).map((s) => (
              <div key={s.label} className="flex min-h-6 items-center gap-2">
                <span className="min-w-0 flex-1">{s.label}</span>
                <span className="px-1.5">
                  <Kbd>{s.keys}</Kbd>
                </span>
              </div>
            ))}
          </div>
        ))}
      </div>
    </section>
  )
}

const modelSize = (n: number) => (n >= 1_000_000_000 ? `${(n / 1_000_000_000).toFixed(1)} GB` : `${Math.round(n / 1_000_000)} MB`)
const modelLangs = (m: SpeechModel) =>
  m.languages.length === 1 && m.languages[0] === "en" ? "English" : m.languages.length > 4 ? `${m.languages.length} languages` : m.languages.join(", ")

export function VoicePanel() {
  const host = useBoard((s) => s.localHostId)
  const [fast, setFast] = useState(false)
  const result = useAtomValue(query("speech.status", host ?? "", undefined, { refresh: fast ? "1 second" : undefined }))
  const st = resultValue(result)
  const [doing, setDoing] = useState<string | null>(null)
  const [action, run] = useAction()
  const confirm = useConfirm()
  const downloading = st?.downloading ?? null
  if ((downloading !== null) !== fast) setFast(downloading !== null)
  const err = action.error ?? resultError(result)
  const act = <A, E>(what: string, change: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) => {
    setDoing(what)
    return run(change)
  }
  const busy = action.busy ? doing : null
  const cantRecord = cannotRecord()
  return (
    <section>
      <PanelHeading
        title="Voice input"
        description={`Dictate into a message with the microphone beside it, or ${DICTATION_KEYS} in the field. It's transcribed on this server, with a model it downloads.`}
        help={
          <>
            Press {DICTATION_KEYS} once to start and again to finish, or hold it down while you speak; Esc cancels. A recording can be up to five minutes.
            Nothing you say leaves this server: the models come from Hugging Face (transcribe.cpp&apos;s builds, as T3 Code uses), and once one is downloaded,
            dictation works offline. The model is loaded the first time you dictate, and let go after ten minutes without.
          </>
        }
      />
      {!st || host === null ? (
        err && <div className="mt-4 text-[12.5px] text-red-400">{err}</div>
      ) : (
        <div className="mt-5 space-y-3 text-[12.5px] text-muted">
          {st.unsupported !== null && <div className="rounded-lg border border-line p-3">This server can't transcribe: {st.unsupported}.</div>}
          {cantRecord !== null && <div className="rounded-lg border border-amber-500/30 bg-amber-500/5 p-3 text-amber-200">{cantRecord}.</div>}
          {err && <div className="text-red-400">{err}</div>}
          <ErrBox
            error={st.failed && `Downloading ${st.models.find((m) => m.id === st.failed?.model)?.name ?? st.failed.model} failed: ${st.failed.reason}`}
            mono
          />
          <div className="divide-y divide-line rounded-xl border border-line">
            {st.models.map((m) => {
              const active = st.active === m.id
              const mine = downloading?.model === m.id ? downloading : null
              return (
                <div key={m.id} className="flex items-start gap-3 p-3">
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-x-2 text-[13px] text-fg">
                      {m.name}
                      {m.recommended && <span className="rounded bg-accent/15 px-1.5 text-[10.5px] text-accent">Recommended</span>}
                      {active && (
                        <span className="flex items-center gap-1 text-[11.5px] text-green-400">
                          <Check size={12} /> In use
                        </span>
                      )}
                    </div>
                    <div>
                      {m.description} · {modelLangs(m)} · {modelSize(m.size)}
                    </div>
                    {mine && (
                      <div className="space-y-1 pt-1">
                        <div className="flex items-center gap-2 text-fg">
                          <Loader2 size={12} className="animate-spin text-accent" />
                          {mine.phase === "downloading" ? `Downloading… ${modelSize(mine.received)} of ${modelSize(mine.total)}` : "Checking the download…"}
                        </div>
                        <div className="h-1 overflow-hidden rounded bg-line">
                          <div className="h-full bg-accent" style={{ width: `${Math.round((mine.received / Math.max(1, mine.total)) * 100)}%` }} />
                        </div>
                      </div>
                    )}
                  </div>
                  <div className={clsx("flex shrink-0 items-center gap-1.5", st.unsupported !== null && "hidden")}>
                    {mine ? (
                      <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => void act("cancel", mutate("speech.cancel", host, undefined))}>
                        Cancel
                      </Button>
                    ) : m.installed ? (
                      <>
                        {!active && (
                          <Button size="sm" disabled={!!busy} onClick={() => void act(`use ${m.id}`, mutate("speech.select", host, { model: m.id }))}>
                            Use
                          </Button>
                        )}
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={!!busy}
                          onClick={() =>
                            confirm.ask({
                              title: "Remove the model",
                              body: `Delete ${m.name} (${modelSize(m.size)}) from this server? You can download it again.`,
                              action: "Remove",
                              danger: true,
                              onConfirm: () => act(`remove ${m.id}`, mutate("speech.remove", host, { model: m.id })),
                            })
                          }
                        >
                          Remove
                        </Button>
                      </>
                    ) : (
                      <Button
                        size="sm"
                        disabled={!!busy || downloading !== null}
                        onClick={() => void act(`download ${m.id}`, mutate("speech.download", host, { model: m.id }))}
                      >
                        {busy === `download ${m.id}` && <Loader2 size={12} className="animate-spin" />} Download
                      </Button>
                    )}
                  </div>
                </div>
              )
            })}
          </div>
        </div>
      )}
      {confirm.dialog}
    </section>
  )
}

const spaced = (pin: string): string => (pin.length === 6 ? `${pin.slice(0, 3)} ${pin.slice(3)}` : pin)
const clock = (secs: number): string => `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`

export function NetworkPanel() {
  const localHostId = useBoard((s) => s.localHostId)
  const token = useAtomValue(tokenAtom)
  const { info } = useHostInfo(localHostId)
  const [showToken, setShowToken] = useState(false)
  const port = window.location.port || (window.location.protocol === "https:" ? "443" : "80")
  const networkUrl = info ? `http://${info.hostname}:${port}/?token=${token}` : ""
  return (
    <section>
      <PanelHeading
        title="Network access"
        description="Open the board from another machine. The token in its URL grants full control, so share it only over a trusted network."
      />
      <div className="mt-5">
        <Field
          label="This board's URL"
          help={
            <>
              The server listens on all interfaces by default (<code>--host</code> / <code>HUNTAWAY_HOST</code> to change). Whoever has the token can do
              anything on the board, including running agents: share it only over a trusted network such as a VPN or Tailscale.
            </>
          }
        >
          <div className="flex items-center gap-2">
            <Input readOnly className="font-mono text-[11.5px]" value={showToken ? networkUrl : networkUrl.replace(/token=.*/, "token=••••••••")} />
            <Button size="sm" onClick={() => setShowToken(!showToken)}>
              {showToken ? "Hide" : "Reveal"}
            </Button>
            <Button size="sm" onClick={() => void navigator.clipboard.writeText(networkUrl)}>
              Copy
            </Button>
          </div>
        </Field>
        {localHostId !== null && <PairedDevices hostId={localHostId} />}
      </div>
    </section>
  )
}

function PinCard({ pairing, onNew, onStop, busy }: { pairing: Pairing; onNew: () => void; onStop: () => void; busy: boolean }) {
  const now = useNow(1000)
  const left = Math.max(0, Math.floor((DateTime.toEpochMillis(DateTime.makeUnsafe(pairing.expires_at)) - now) / 1000))
  return (
    <div className="rounded-xl border border-accent/40 bg-accent/5 px-4 py-3">
      <div className="text-[12.5px] text-muted">In the Huntaway app, pick this board and type the PIN:</div>
      <div className="mt-1 font-mono text-[28px] font-semibold tracking-[0.2em] text-fg" aria-label="Pairing PIN">
        {spaced(pairing.pin)}
      </div>
      <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-2 text-[11.5px] text-faint">
        <span>
          Good for {clock(left)} and one phone · {pairing.tries_left} wrong {pairing.tries_left === 1 ? "try" : "tries"} left
        </span>
        <div className="ml-auto flex gap-2">
          <Button size="sm" disabled={busy} onClick={onNew}>
            New PIN
          </Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={onStop}>
            Stop pairing
          </Button>
        </div>
      </div>
    </div>
  )
}

function PairedDevices({ hostId }: { hostId: string }) {
  const [polling, setPolling] = useState(false)
  const result = useAtomValue(query("hub.devices.list", hostId, undefined, polling ? { refresh: "2 seconds" } : undefined))
  const read = resultValue(result)
  const showing = read === undefined ? null : read.pairing !== null
  if (showing !== null && showing !== polling) setPolling(showing)
  const [start, startPairing] = useMutation("hub.devices.startPairing")
  const [stop, stopPairing] = useMutation("hub.devices.stopPairing")
  const [revoke, revokeDevice] = useMutation("hub.devices.revoke")
  const begin = () => void startPairing(hostId, undefined)
  const end = () => void stopPairing(hostId, undefined)
  const error = start.error ?? stop.error ?? revoke.error
  return (
    <Group
      title="Phones"
      help="The Huntaway phone app finds this board on the same network and pairs with it by a PIN shown here. A paired phone sees the board and works its tasks (answers prompts, sends messages, starts and stops them) on this host and every host it links, but can't change settings, open terminals or link hosts. A PIN is good for 5 minutes, one phone and 5 wrong tries. Unpair a phone to cut it off at once."
    >
      <Loading result={result}>
        {(list) => (
          <div className="space-y-3">
            {list.pairing !== null ? (
              <PinCard pairing={list.pairing} busy={start.busy || stop.busy} onNew={begin} onStop={end} />
            ) : (
              <Button disabled={start.busy} onClick={begin}>
                <Smartphone size={13} /> Pair a phone
              </Button>
            )}
            {list.devices.length > 0 && (
              <div className="rounded-xl border border-line">
                {list.devices.map((d: Device) => (
                  <div key={d.id} className="flex items-center gap-3 border-b border-line px-4 py-2.5 last:border-b-0">
                    <Smartphone size={14} className="shrink-0 text-faint" />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13px]">{d.name}</div>
                      <div className="truncate text-[11.5px] text-faint">
                        paired {timeAgo(d.created_at)}
                        {d.last_used_at !== null && ` · used ${timeAgo(d.last_used_at)}`}
                      </div>
                    </div>
                    <Button size="sm" variant="danger" disabled={revoke.busy} onClick={() => void revokeDevice(hostId, { id: d.id })}>
                      Unpair
                    </Button>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </Loading>
      {error !== null && <div className="text-xs text-red-400">{error}</div>}
    </Group>
  )
}
