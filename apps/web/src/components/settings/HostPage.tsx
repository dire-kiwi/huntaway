import { useAtomValue } from "@effect/atom-react"
import { canRunAgents, hostHas, mutate, query, type HostProfile as Profile } from "@huntaway/client"
import { LinkId, type TelemetryPatch, type TelemetryStatus } from "@huntaway/contracts"
import { clsx } from "clsx"
import { type Effect, Exit } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import { ChevronLeft, Loader2, Plus, Server, Trash2 } from "lucide-react"
import { useState, type ReactNode } from "react"
import { useBoard } from "../../state/board"
import { nowMillis } from "../../state/clock"
import { exitError, useAction, useMutation } from "../../state/mutation"
import { navigate } from "../../state/route"
import { profileConfigLabel } from "../boardHelpers"
import { WindowControlsSpace } from "../layout/WindowControls"
import { Button, IconButton, MenuButton, millisOf, Modal, resultError, resultValue, timeAgo, Toggle, useConfirm } from "../ui"
import { HostClaudeConfigs } from "./ClaudeConfigs"
import { HostSpaces } from "./HostSpaces"
import { HostVersion } from "./hosts/HostRow"
import { AgentDefaultsRow, SettingsSyncRow, SocksProxyRow, TerminalToolsRow } from "./hosts/hostRows"
import { hubRpc } from "./hosts/hub"
import { ProfileForm } from "./hosts/ProfileForm"
import { ErrBox, SelectField, TextField } from "./parts"
import { HostService, RemoteServer } from "./server/RemoteServer"
import { ServerPanel } from "./Server"

const MODE: Record<string, string> = { local: "this hub's own host", outbound: "linked by URL", inbound: "dials in", ssh: "over SSH" }
const SESSION: Record<string, string> = { wayland: "a Wayland session", x11: "an X11 session", macos: "macOS" }
const LOGS: ReadonlyArray<readonly [TelemetryStatus["logs"], string]> = [
  ["off", "None"],
  ["warn", "Warnings and errors"],
  ["info", "All of them"],
]
const TEL_STATE: Record<TelemetryStatus["state"], readonly [string, string]> = {
  off: ["bg-line-strong", "Off"],
  ok: ["bg-emerald-400", "Sending"],
  retrying: ["bg-amber-400", "Retrying"],
  error: ["bg-red-400", "Not sending"],
}

const mb = (n: number) => `${(n / 1_000_000).toFixed(1)} MB`

function inTime(iso: string): string {
  const s = Math.max(0, (millisOf(iso) - nowMillis()) / 1000)
  return s < 60 ? "in under a minute" : s < 3600 ? `in ${Math.round(s / 60)}m` : `in ${Math.round(s / 3600)}h`
}

function HostSection({ title, description, children }: { title: string; description: string; children: ReactNode }) {
  return (
    <section>
      <h2 className="mb-1 text-[13px] font-semibold">{title}</h2>
      <p className="mb-3 text-[12.5px] text-muted">{description}</p>
      {children}
    </section>
  )
}

export function HostPage({ hostId }: { hostId: string }) {
  const host = useBoard((s) => s.hosts.find((h) => h.id === hostId))
  const hostCount = useBoard((s) => s.hosts.length)
  const confirm = useConfirm()
  if (!host) return <div className="p-8 text-muted">Host not found.</div>
  const agents = canRunAgents(host)
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-2 border-b border-line px-3">
        <MenuButton />
        <IconButton className="no-drag" onClick={() => navigate({ name: "settings", tab: "hosts" })}>
          <ChevronLeft size={16} />
        </IconButton>
        <button className="no-drag text-[12.5px] text-muted hover:text-fg" onClick={() => navigate({ name: "settings", tab: "hosts" })}>
          Settings
        </button>
        <span className="text-faint">/</span>
        <Server size={14} className="text-muted" />
        <h1 className="text-[14px] font-semibold">{host.name}</h1>
        <span className={clsx("h-1.5 w-1.5 rounded-full", host.connected ? "bg-emerald-400" : "bg-red-400")} />
        <WindowControlsSpace side="right" className="-mr-3" />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-2xl space-y-8 p-6">
          <section className="space-y-1 text-[12.5px] text-muted">
            <div>
              {MODE[host.mode] ?? host.mode}
              {host.url ? ` · ${host.url}` : ""}
              {!host.connected && host.last_seen ? ` · offline, last seen ${timeAgo(host.last_seen)}` : ""}
            </div>
            <HostVersion host={host} />
            {host.connected && !agents && <div>Board only: this host can&apos;t run agents (no claude or ia-shim). New projects go on hosts that can.</div>}
          </section>
          {!host.connected ? (
            <p className="text-[13px] text-muted">This host is offline. Its settings can be changed once it reconnects.</p>
          ) : (
            <>
              {agents && (
                <HostSection
                  title="Agent defaults"
                  description="For every agent on this host. A model set on a thread, project or profile, an effort set on a thread, or a permission mode set on a thread or project, takes precedence."
                >
                  <AgentDefaultsRow host={host} showName={false} />
                </HostSection>
              )}
              {hostHas(host, "settings_sync") && (
                <HostSection
                  title="Settings sync"
                  description="On unless switched off: the board's settings are the same on every host, whichever one you use. The agent defaults, terminal tools, experiments, global skills, MCP servers and skill sources, the profiles themselves with their settings, skill switches and approvals, and agent configs' options sync; profiles and configs are matched by name. A profile removed elsewhere stays on a host where it still has projects or tasks. Folders, logins, tokens, links and the SOCKS proxy stay each host's own."
                >
                  <SettingsSyncRow host={host} />
                </HostSection>
              )}
              {agents && <HostClaudeConfigs hostId={host.id} canCopy={hostCount > 1} />}
              {agents && <HostProfiles hostId={host.id} />}
              <HostSection
                title="Terminal tools"
                description="TUI programs or scripts to open from a task, next to its Terminal tab. Each runs in its own tmux session in the task's worktree, through your login shell, and keeps running while the board is open; a couple of minutes after the last board showing it closes, it ends."
              >
                <TerminalToolsRow host={host} />
              </HostSection>
              <SocksProxyRow host={host} />
              <HostTelemetry hostId={host.id} />
              {host.local ? <ServerPanel small /> : <RemoteServer hostId={host.id} />}
              <HostService hostId={host.id} />
              {agents && <HostDesktop hostId={host.id} />}
              <HostSpaces host={host} />
            </>
          )}
          {!host.local && (
            <section>
              <h2 className="mb-3 text-[13px] font-semibold">Remove</h2>
              <div className="flex items-center gap-3 rounded-xl border border-line px-4 py-3 text-[12.5px] text-muted">
                <span className="flex-1">Take this host off the board. Its projects, threads and agents stay on the host.</span>
                <Button
                  size="sm"
                  variant="danger"
                  onClick={() =>
                    confirm.ask({
                      title: `Remove ${host.name}`,
                      body: `Remove ${host.name} from this board? Its projects, threads and agents stay on that host.`,
                      action: "Remove from board",
                      danger: true,
                      onConfirm: () => hubRpc("hub.hosts.remove", { id: LinkId.make(host.id) }).then(() => navigate({ name: "settings", tab: "hosts" }, true)),
                    })
                  }
                >
                  <Trash2 size={12} /> Remove from board
                </Button>
              </div>
            </section>
          )}
          {confirm.dialog}
        </div>
      </div>
    </div>
  )
}

function HostProfiles({ hostId }: { hostId: string }) {
  const profiles = useBoard((s) => s.profiles).filter((p) => p.host_id === hostId)
  const claudeConfigs = useBoard((s) => s.claudeConfigs)
  const [editing, setEditing] = useState<Profile | "new" | null>(null)
  const confirm = useConfirm()
  const [, deleteProfile] = useMutation("profiles.delete")
  return (
    <section>
      <div className="mb-3 flex items-center justify-between">
        <h2 className="text-[13px] font-semibold">Profiles on this host</h2>
        <Button size="sm" onClick={() => setEditing("new")}>
          <Plus size={13} /> Add profile
        </Button>
      </div>
      <div className="divide-y divide-line rounded-xl border border-line">
        {profiles.map((p) => (
          <div key={p.id} className="flex items-center gap-3 px-4 py-2.5">
            <div className="w-28 shrink-0 truncate text-[12.5px]">{p.name}</div>
            <div className="min-w-0 flex-1 truncate text-[11.5px] text-faint">
              {profileConfigLabel({ claudeConfigs }, p)}
              {p.default_model ? ` · ${p.default_model}` : ""}
            </div>
            <Button size="sm" variant="ghost" onClick={() => setEditing(p)}>
              Edit
            </Button>
            <Button
              size="sm"
              variant="ghost"
              title="Delete"
              onClick={() =>
                confirm.ask({
                  title: `Delete profile ${p.name}`,
                  body: `Delete profile "${p.name}" on this host, with all its projects and tasks here?`,
                  action: "Delete profile",
                  danger: true,
                  onConfirm: () => deleteProfile(p.host_id, { id: p.id }),
                })
              }
            >
              <Trash2 size={13} />
            </Button>
          </div>
        ))}
        {profiles.length === 0 && <div className="px-4 py-3 text-[12.5px] text-faint">No profiles yet.</div>}
      </div>
      {editing && (
        <Modal title={editing === "new" ? "Add profile" : `Edit ${editing.name}`} onClose={() => setEditing(null)}>
          <ProfileForm hostId={hostId} initial={editing === "new" ? undefined : editing} onDone={() => setEditing(null)} onCancel={() => setEditing(null)} />
        </Modal>
      )}
      {confirm.dialog}
    </section>
  )
}

const formOf = (t: TelemetryStatus) => ({
  url: t.url ?? "",
  database: t.database || "huntaway",
  user: t.user ?? "",
  password: "",
  logs: t.logs,
  agents: t.agents,
})

function HostTelemetry({ hostId }: { hostId: string }) {
  const status = resultValue(useAtomValue(query("admin.telemetry", hostId, undefined, { refresh: "15 seconds" }))) ?? null
  const [form, setForm] = useState<ReturnType<typeof formOf> | null>(null)
  const [tested, setTested] = useState<{ ok: boolean; error: string | null } | null>(null)
  const [{ busy, error }, run] = useAction()
  const [, update] = useMutation("admin.updateTelemetry")
  const confirm = useConfirm()
  if (form === null && status !== null) setForm(formOf(status))
  if (!status || !form) return null
  const set = (patch: Partial<ReturnType<typeof formOf>>) => {
    setForm({ ...form, ...patch })
    setTested(null)
  }
  const saved = formOf(status)
  const dirty =
    form.url.trim() !== saved.url ||
    form.database.trim() !== saved.database ||
    form.user.trim() !== saved.user ||
    form.password !== "" ||
    form.logs !== saved.logs ||
    form.agents !== saved.agents
  const change = (): TelemetryPatch => ({
    url: form.url.trim() || null,
    database: form.database.trim() || null,
    user: form.user.trim() || null,
    ...(form.password ? { password: form.password } : {}),
    logs: form.logs,
    agents: form.agents,
  })
  const turnOff = () =>
    confirm.ask({
      title: "Turn telemetry off",
      body: "Stop sending this host's telemetry? The rows that haven't been sent yet are deleted. What's already in ClickHouse stays there.",
      action: "Turn off",
      danger: true,
      onConfirm: () =>
        update(hostId, { patch: { url: null } }).then((exit) => {
          const failed = exitError(exit)
          if (failed !== null) throw new Error(failed)
          if (Exit.isSuccess(exit)) setForm(formOf(exit.value))
        }),
    })
  const save = () =>
    saved.url && !form.url.trim() && status.from === "settings"
      ? turnOff()
      : void run(mutate("admin.updateTelemetry", hostId, { patch: change() })).then((exit) => {
          if (Exit.isSuccess(exit)) setForm(formOf(exit.value))
        })
  const test = () =>
    void run(mutate("admin.testTelemetry", hostId, { patch: form.url.trim() ? change() : {} })).then((exit) => {
      if (Exit.isSuccess(exit)) setTested(exit.value)
    })
  const queued = Object.values(status.queued).reduce((a, b) => a + b, 0)
  const [dot, label] = TEL_STATE[status.state]
  return (
    <section>
      <h2 className="mb-1 text-[13px] font-semibold">Telemetry</h2>
      <p className="mb-3 text-[12.5px] text-muted">
        Send this host's runs, costs, agents' events and logs to a ClickHouse of your own, to query across hosts and keep for longer. Only the profiles that say
        so send their tasks', and never prompts, messages, tool input or output, or diffs. Create the tables first with{" "}
        <span className="font-mono text-fg">huntaway telemetry init</span>.
      </p>
      <div className="space-y-3 rounded-xl border border-line px-4 py-3">
        <div className="flex items-center gap-2 text-[12.5px]" data-testid="telemetry-state">
          <span className={clsx("h-1.5 w-1.5 shrink-0 rounded-full", dot)} />
          <span className="text-fg">{label}</span>
          <span className="text-muted">
            {status.state !== "off" && `${queued} waiting`}
            {status.last_ok_at && ` · last sent ${timeAgo(status.last_ok_at)}`}
            {status.sent > 0 && ` · ${status.sent} rows since the server started`}
            {status.dropped > 0 && ` · ${status.dropped} dropped`}
            {status.from === "flag" && status.flag_url && ` · to ${status.flag_url}, from --telemetry-url`}
            {status.next_attempt_at && status.state !== "ok" && ` · trying again ${inTime(status.next_attempt_at)}`}
          </span>
        </div>
        {status.state !== "ok" && <ErrBox error={status.last_error} mono />}
        <div className="grid grid-cols-2 gap-3">
          <TextField
            label="ClickHouse URL"
            hint={status.from === "flag" ? "Set here, it's used instead of --telemetry-url's." : undefined}
            value={form.url}
            onValue={(url) => set({ url })}
            placeholder="http://192.168.1.10:8123"
            spellCheck={false}
          />
          <TextField label="Database" value={form.database} onValue={(database) => set({ database })} placeholder="huntaway" spellCheck={false} />
          <TextField
            label="User"
            hint="A login that can only insert, one for each host."
            value={form.user}
            onValue={(user) => set({ user })}
            placeholder="huntaway_host"
            spellCheck={false}
            autoComplete="off"
          />
          <TextField
            label="Password"
            type="password"
            value={form.password}
            onValue={(password) => set({ password })}
            placeholder={status.has_password ? "Saved (type to change)" : ""}
            autoComplete="new-password"
          />
        </div>
        <SelectField
          label="The server's log lines"
          value={form.logs}
          onChange={(picked) => {
            const logs = LOGS.find(([v]) => v === picked)?.[0]
            if (logs) set({ logs })
          }}
          options={LOGS}
        />
        <div className="space-y-1.5">
          <Toggle checked={form.agents} onChange={(agents) => set({ agents })} label="Include the agents' own events" />
          <span className="block text-xs text-faint">
            Claude Code's and Codex's OpenTelemetry events (API requests, tool calls and their times), for the profiles that send, unless a login already sends
            its own. Without who's logged in, or what tools were given and gave back.
          </span>
        </div>
        {tested && (
          <div className={clsx("rounded p-2 text-[12px] whitespace-pre-wrap", tested.ok ? "bg-emerald-500/10 text-emerald-300" : "bg-red-500/10 text-red-300")}>
            {tested.ok ? "ClickHouse took a test insert." : tested.error}
          </div>
        )}
        <ErrBox error={error} />
        <div className="flex items-center justify-end gap-2">
          {status.url && (
            <Button size="sm" variant="ghost" onClick={turnOff} disabled={busy}>
              Turn off
            </Button>
          )}
          <Button size="sm" onClick={test} disabled={busy || (!form.url.trim() && !status.url && !status.flag_url)}>
            Test
          </Button>
          <Button size="sm" variant="primary" onClick={save} disabled={busy || !dirty}>
            Save
          </Button>
        </div>
      </div>
      {confirm.dialog}
    </section>
  )
}

function HostDesktop({ hostId }: { hostId: string }) {
  const [fast, setFast] = useState(false)
  const result = useAtomValue(query("desktop.status", hostId, undefined, { refresh: fast ? "1 second" : "15 seconds" }))
  const st = resultValue(result) ?? null
  const [check, setCheck] = useState<string | null>(null)
  const [doing, setDoing] = useState<string | null>(null)
  const [action, run] = useAction()
  const confirm = useConfirm()
  const installing = !!st?.install && st.install.phase !== "done" && st.install.phase !== "failed"
  if (installing !== fast) setFast(installing)
  if (!st) return null

  const busy = action.busy ? doing : null
  const err = action.error ?? resultError(result)
  const act = <A, E>(what: string, change: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) => {
    setDoing(what)
    return run(change)
  }
  const inst = st.installed
  const outdated = inst?.source === "installed" && st.release && inst.version !== st.release.version
  const failed = st.install?.phase === "failed" ? st.install : null
  const d = st.driver

  return (
    <section>
      <div className="mb-1 flex items-center justify-between gap-2">
        <h2 className="text-[13px] font-semibold">Computer use</h2>
        <div className="flex items-center gap-2">
          {inst && (
            <Button
              size="sm"
              variant="ghost"
              disabled={!!busy || installing}
              onClick={() =>
                void act("check", mutate("desktop.check", hostId, undefined)).then((exit) => {
                  if (Exit.isSuccess(exit)) setCheck(exit.value.check)
                })
              }
            >
              {busy === "check" && <Loader2 size={12} className="animate-spin" />} Check
            </Button>
          )}
          {st.release && (!inst || outdated) && (
            <Button size="sm" disabled={!!busy || installing} onClick={() => void act("install", mutate("desktop.install", hostId, undefined))}>
              {installing ? <Loader2 size={12} className="animate-spin" /> : null}
              {outdated ? `Update Cua Driver to ${st.release.version}` : `Install Cua Driver ${st.release.version}`}
            </Button>
          )}
          {inst?.source === "installed" && (
            <Button
              size="sm"
              variant="ghost"
              disabled={!!busy || installing}
              onClick={() =>
                confirm.ask({
                  title: "Remove Cua Driver",
                  body: `Remove Cua Driver ${inst.version} from this host? Agents here lose their desktop tools from their next run.`,
                  action: "Remove",
                  danger: true,
                  onConfirm: () => act("remove", mutate("desktop.uninstall", hostId, undefined)),
                })
              }
            >
              Remove
            </Button>
          )}
        </div>
      </div>
      <div className="space-y-2 text-[12.5px] text-muted">
        <p>
          Let agents on this host see and use its desktop through{" "}
          <a className="text-accent hover:underline" href="https://github.com/trycua/cua" target="_blank" rel="noreferrer">
            Cua Driver
          </a>
          : they read apps' windows and click and type in them, in the background, without taking the pointer or focus. Looking needs no approval; acting,
          starting apps and the clipboard ask first, unless the task runs in Bypass. One task drives the desktop at a time, and nothing runs while the screen is
          locked.
        </p>
        {installing && st.install && (
          <div className="space-y-1">
            <div className="flex items-center gap-2 text-fg">
              <Loader2 size={13} className="animate-spin text-accent" />
              {st.install.phase === "downloading"
                ? `Downloading Cua Driver ${st.install.version}… ${mb(st.install.received)} of ${mb(st.install.total)}`
                : `${st.install.phase.charAt(0).toUpperCase()}${st.install.phase.slice(1)}…`}
            </div>
            <div className="h-1 overflow-hidden rounded bg-line">
              <div className="h-full bg-accent" style={{ width: `${Math.round((st.install.received / Math.max(1, st.install.total)) * 100)}%` }} />
            </div>
          </div>
        )}
        <ErrBox error={failed && `Install failed: ${failed.error}`} mono />
        {!st.release && !inst && <div>Cua Driver has no release for this host's platform ({st.platform}).</div>}
        {inst && (
          <div className="space-y-1">
            <div>
              {inst.source === "installed"
                ? `Cua Driver ${inst.version}`
                : inst.source === "env"
                  ? "Cua Driver from HUNTAWAY_CUA_DRIVER"
                  : "Cua Driver from PATH"}
              , <span className="font-mono break-all text-fg">{inst.path}</span>
            </div>
            <div>
              {st.session
                ? `On ${SESSION[st.session] ?? st.session}`
                : "No graphical session found: the driver needs one (DISPLAY or WAYLAND_DISPLAY), so log in on that machine"}
              {st.locked ? ", with the screen locked" : ""}.{" "}
              {d.state === "running"
                ? `The driver is running${d.version ? ` (${d.version})` : ""}${d.last_call_at ? `, last used ${timeAgo(d.last_call_at)}` : ""}.`
                : d.state === "starting"
                  ? "The driver is starting."
                  : "The driver starts when an agent uses the desktop."}
              {st.in_use_by && <> In use by “{st.in_use_by.title}”.</>}
            </div>
            {d.state === "failed" && <ErrBox error={d.error} mono />}
            {check !== null && <pre className="max-h-48 overflow-auto rounded bg-raised p-2 font-mono text-[11.5px] whitespace-pre-wrap text-fg">{check}</pre>}
            <div className="pt-1">
              <Toggle
                checked={st.enabled}
                onChange={(v) => void act("enable", mutate("desktop.setEnabled", hostId, { enabled: v }))}
                label={<span>Let agents on this host use its desktop (from their next run)</span>}
              />
            </div>
            {st.session === "wayland" && (
              <div className="text-[12px] text-faint">
                On Hyprland, Cua's background input needs its experimental plugin; without it, agents can act only in the foreground (moving the pointer and
                focus), which they ask you for first.
              </div>
            )}
          </div>
        )}
        <ErrBox error={err} />
      </div>
      {confirm.dialog}
    </section>
  )
}
