import { useAtomRefresh, useAtomValue } from "@effect/atom-react"
import { canRunAgents, hubJoinAtom, hubSshKeyAtom, nearbyHostsAtom } from "@huntaway/client"
import { LinkId, type Host } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { Copy, Loader2, Radar, RefreshCw, Server, Trash2 } from "lucide-react"
import { useState } from "react"
import { useBoard } from "../../../state/board"
import { useAction, useMutation } from "../../../state/mutation"
import { navigate } from "../../../state/route"
import { useShallow } from "../../boardHelpers"
import { Button, copyText, Field, Help, Input, Modal, resultError, resultValue, Select, timeAgo, ToggleField, useConfirm } from "../../ui"
import { SaveFooter } from "../parts"
import { clusterOf, hostUpdateAtom, hubRpc, offerOf, updateHosts, useHubMutation, useUpdateCommit } from "./hub"

const MODE_LABEL: Record<Host["mode"], string> = {
  local: "this host",
  outbound: "linked by URL",
  inbound: "dials in",
  ssh: "over SSH",
  reverse: "links this host",
  hub: "this host dials in to it",
  mesh: "in the mesh",
}

const short = (c: string | null | undefined) => (c ? c.slice(0, 7) : null)

export const roleOf = (host: Pick<Host, "id" | "role">, settings: Readonly<Record<string, { readonly role?: Host["role"] }>>): "projects" | "access" =>
  settings[host.id]?.role ?? host.role ?? "projects"

function statusOf(host: Host): { label: string; dot: string } {
  if (host.local) return { label: host.connected ? "Connected" : "Reconnecting…", dot: host.connected ? "bg-emerald-400" : "bg-red-400" }
  if (host.status === "needs_update") return { label: "Needs an update", dot: "bg-amber-400" }
  if (host.status === "refused") return { label: "Refused", dot: "bg-red-400" }
  if (host.status === "offline") return { label: "Offline", dot: "bg-red-400" }
  if (host.status === "connecting" || !host.connected) return { label: "Connecting…", dot: "bg-amber-400 animate-pulse-dot" }
  return { label: "Connected", dot: "bg-emerald-400" }
}

export function HostVersion({ host }: { host: Host }) {
  const local = useBoard((s) => s.hosts.find((h) => h.local))
  const hosts = useBoard((s) => s.hosts)
  const target = useUpdateCommit(local)
  const { phase, error, upToDate } = useAtomValue(hostUpdateAtom(host.id))
  const [, run] = useAction()
  const outdated = host.status === "needs_update"
  if (!host.version && !outdated) return null
  const behind = !host.local && !!host.commit && !!local?.commit && host.commit !== local.commit
  const offer = offerOf(host, local, target)
  const cluster = clusterOf(host, hosts, local, target)
  const others = cluster.length - 1
  const to = offer.release ? `v${offer.to ?? "?"}` : short(offer.to)
  const what = offer.release ? "The host downloads this release and restarts onto it." : "Send this board's code to the host, which rebuilds and restarts."
  return (
    <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11.5px] text-faint">
      {host.version && (
        <span className="font-mono">
          v{host.version}
          {host.protocol !== null ? ` · protocol ${host.protocol}` : ""}
          {short(host.commit) ? ` · ${short(host.commit)}` : ""}
        </span>
      )}
      {outdated && (
        <span className="rounded bg-st-attention/15 px-1.5 py-px text-amber-300" title="It speaks another protocol than this board. Update it.">
          Needs an update
        </span>
      )}
      {behind && !outdated && <span className="text-muted">differs from this board ({short(local?.commit)})</span>}
      {offer.can && !phase && (
        <button
          type="button"
          className="text-accent hover:underline"
          onClick={() => void run(updateHosts(cluster, local, target))}
          title={
            others > 0
              ? `${what} The ${others} other host${others === 1 ? "" : "s"} that differ${others === 1 ? "s" : ""} from this board update too. Agents keep running.`
              : `${what} Agents keep running.`
          }
        >
          Update to {to}
          {others > 0 ? ` · all ${others + 1} hosts` : ""}
        </button>
      )}
      {phase && <span className="text-st-progress">{phase.replace("_", " ")}…</span>}
      {upToDate && !phase && <span className="text-muted">already up to date</span>}
      {error && <span className="text-red-400">{error}</span>}
    </div>
  )
}

export function HostRow({ host }: { host: Host }) {
  const [renaming, setRenaming] = useState(false)
  const [name, setName] = useState(host.name)
  const [rename, update] = useHubMutation("hub.hosts.update")
  const [meshAct, updateMesh] = useHubMutation("hub.hosts.update")
  const [uplinkAct, updateUplink] = useHubMutation("hub.hosts.update")
  const [roleAct, updateRole] = useMutation("host.updateSettings")
  const [showRenameError, setShowRenameError] = useState(true)
  const confirm = useConfirm()
  const settings = useBoard((s) => s.hostSettings)
  const through = useBoard((s) => (host.through ? (s.hosts.find((h) => h.id === host.through)?.name ?? null) : null))
  const status = statusOf(host)
  const away = !host.local && host.status !== "connected" && host.status !== undefined
  const role = roleOf(host, settings)
  const save = () => {
    setRenaming(false)
    const to = name.trim()
    if (!to || to === host.name || rename.busy) return
    setShowRenameError(true)
    void update({ id: LinkId.make(host.id), name: to })
  }
  const showUplink = !host.local && host.mode !== "mesh" && host.mode !== "reverse" && host.mode !== "hub" && (host.uplink || host.connected)
  return (
    <div className="flex items-center gap-3 rounded-xl border border-line px-4 py-3" data-host={host.id}>
      <Server size={15} className="shrink-0 text-muted" />
      <div className="min-w-0 flex-1">
        {renaming ? (
          <Input
            autoFocus
            aria-label="Host name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            onBlur={save}
            onKeyDown={(e) => (e.key === "Enter" ? e.currentTarget.blur() : e.key === "Escape" && setRenaming(false))}
            className="h-7 max-w-xs"
          />
        ) : (
          <div className="flex items-center gap-2 text-[13px] font-medium">
            {host.name}
            <span className={clsx("h-1.5 w-1.5 rounded-full", status.dot)} title={status.label} />
          </div>
        )}
        <div className="truncate text-[11.5px] text-faint">
          {host.mode === "mesh" && through ? `through ${through}` : MODE_LABEL[host.mode]}
          {host.url ? ` · ${host.url}` : ""}
          {away ? ` · ${status.label.toLowerCase()}${host.status_reason ? `: ${host.status_reason}` : ""}` : ""}
          {!host.connected && host.last_seen ? ` · last seen ${timeAgo(host.last_seen)}` : ""}
          {host.connected && host.agents === false ? " · board only (can't run agents)" : ""}
        </div>
        <HostVersion host={host} />
        {showRenameError && rename.error && <div className="mt-1 text-xs text-red-400">Couldn't rename it: {rename.error}</div>}
        {host.connected && (
          <div className="mt-2 flex items-center gap-1.5 text-[12.5px]">
            <span className="text-muted">For</span>
            {settings[host.id] !== undefined ? (
              <Select
                aria-label={`What ${host.name} is for`}
                className="h-7 rounded-md border border-line bg-panel px-1.5 text-[12.5px] outline-none"
                value={role}
                disabled={roleAct.busy}
                onChange={(v) => void updateRole(host.id, { patch: { role: v === "access" ? "access" : "projects" } })}
              >
                <option value="projects">Projects</option>
                <option value="access">Access only</option>
              </Select>
            ) : (
              <span>{role === "access" ? "Access only" : "Projects"}</span>
            )}
            <Help label="What this host is for">
              A host for projects holds projects and runs their agents. A host for access only is a way in to the board, like a public hub: it isn&apos;t
              offered for new projects. With settings sync on, its settings, skills and MCP servers are kept the same as the other hosts&apos; either way.
            </Help>
            {roleAct.error && <span className="text-xs text-red-400">{roleAct.error}</span>}
          </div>
        )}
        {host.mesh !== undefined && (
          <div className="mt-2 space-y-1">
            <ToggleField
              checked={host.mesh}
              onChange={(on) => !meshAct.busy && void updateMesh({ id: LinkId.make(host.id), mesh: on })}
              label={`Let ${host.name} reach this board`}
              help={
                <>
                  <span className="block">
                    On, {host.name}&apos;s board shows this host and the hosts it reaches, and their projects, as this board shows {host.name}&apos;s, and
                    settings sync (skills and MCP servers too) reaches the hosts beyond it. Off, only this host reaches {host.name}.
                  </span>
                  {host.mode === "inbound" && (
                    <span className="block">
                      {host.name} dials in with the hub token, which any host given it holds, so a host that dials in for the first time starts with this off,
                      and any host given that token could claim to be {host.name} while it is away. Off, settings don&apos;t sync with {host.name} either, nor
                      through it.
                    </span>
                  )}
                </>
              }
            />
            {meshAct.error && <div className="text-xs text-red-400">{meshAct.error}</div>}
          </div>
        )}
        {showUplink && (
          <div className="mt-2 space-y-1">
            <ToggleField
              checked={host.uplink}
              onChange={(on) => !uplinkAct.busy && void updateUplink({ id: LinkId.make(host.id), uplink: on })}
              label="Let this host's agents use this board"
              help={
                <>
                  <span className="block">
                    Agents on {host.name}, in the profiles whose assistant runs there, can list, read, create and change this board&apos;s projects and tasks
                    (and its other hosts&apos;), with the access that profile has here. Off, they only see their own host&apos;s board and the hosts it links.
                  </span>
                  {host.mode === "inbound" && (
                    <span className="block">
                      {host.name} dials in to this board, which knows it only by the id it gives with the hub token: any host given that token could claim to be
                      it. A host linked over SSH or by URL can&apos;t be stood in for.
                    </span>
                  )}
                </>
              }
            />
            {host.uplink && host.mode === "inbound" && (
              <div className="text-[11.5px] text-amber-200/90">It dials in, so any host given the hub token could claim to be it.</div>
            )}
            {uplinkAct.error && <div className="text-xs text-red-400">{uplinkAct.error}</div>}
          </div>
        )}
      </div>
      <Button size="sm" onClick={() => navigate({ name: "host", hostId: host.id })}>
        Configure
      </Button>
      {!host.local && host.mode !== "mesh" && (
        <>
          <Button size="sm" variant="ghost" disabled={rename.busy} onClick={() => (setName(host.name), setShowRenameError(false), setRenaming(true))}>
            {rename.busy && <Loader2 size={12} className="animate-spin" />} Rename
          </Button>
          <Button
            size="sm"
            variant="ghost"
            title="Remove from this board (its data stays on the host)"
            aria-label={`Remove ${host.name}`}
            onClick={() =>
              confirm.ask({
                title: `Remove ${host.name}`,
                body: `Remove ${host.name} from this board? Its projects and agents stay on that host.`,
                action: "Remove from board",
                danger: true,
                onConfirm: () => hubRpc("hub.hosts.remove", { id: LinkId.make(host.id) }),
              })
            }
          >
            <Trash2 size={13} />
          </Button>
        </>
      )}
      {confirm.dialog}
    </div>
  )
}

function CopyLine({ value, secret }: { value: string; secret?: boolean }) {
  const [show, setShow] = useState(!secret)
  return (
    <div className="flex items-center gap-2">
      <Input readOnly value={show ? value : "•".repeat(24)} className="font-mono text-[11.5px]" />
      {secret && (
        <Button size="sm" onClick={() => setShow(!show)}>
          {show ? "Hide" : "Reveal"}
        </Button>
      )}
      <Button size="sm" onClick={() => copyText(value)}>
        <Copy size={12} /> Copy
      </Button>
    </div>
  )
}

export function AddHostModal({ url: initialUrl, onClose }: { url?: string | undefined; onClose: () => void }) {
  const [how, setHow] = useState<"ssh" | "url">(initialUrl ? "url" : "ssh")
  const [target, setTarget] = useState("")
  const [bin, setBin] = useState("")
  const [port, setPort] = useState("7879")
  const [sshPort, setSshPort] = useState("22")
  const [url, setUrl] = useState(initialUrl ?? "http://")
  const [token, setToken] = useState("")
  const keyResult = useAtomValue(hubSshKeyAtom)
  const key = resultValue(keyResult)?.public_key ?? null
  const keyError = resultError(keyResult)
  const [sshAct, addSsh] = useHubMutation("hub.hosts.addSsh")
  const [urlAct, addUrl] = useHubMutation("hub.hosts.add")
  const p = Number(port) || 7879
  const binPath = bin.trim() || "/path/to/huntaway"
  const line = key ? `restrict,port-forwarding,permitopen="127.0.0.1:${p}",command="${binPath} ssh-host --port ${p}" ${key}` : "…"
  const mono = "font-mono text-[12px]"
  return (
    <Modal title="Add a host" onClose={onClose} width="max-w-2xl">
      <div className="mb-4 flex gap-1 rounded-lg border border-line bg-panel p-0.5 text-[12.5px]">
        {(
          [
            ["ssh", "Over SSH"],
            ["url", "By URL and token"],
          ] as const
        ).map(([k, lbl]) => (
          <button
            key={k}
            type="button"
            onClick={() => setHow(k)}
            className={clsx("flex-1 rounded-md px-2 py-1", how === k ? "bg-raised text-fg" : "text-muted hover:text-fg")}
          >
            {lbl}
          </button>
        ))}
      </div>
      {how === "ssh" ? (
        <div className="space-y-4">
          <p className="text-[12.5px] text-muted">
            This board connects to <code>huntaway</code> running on the machine through an SSH tunnel. The host only listens on that machine's localhost, and
            its agents keep running if the connection drops.
          </p>
          <div className="grid grid-cols-[1fr_90px] gap-3">
            <Field label="SSH target">
              <Input autoFocus value={target} onChange={(e) => setTarget(e.target.value)} placeholder="user@host" className={mono} />
            </Field>
            <Field label="SSH port">
              <Input value={sshPort} onChange={(e) => setSshPort(e.target.value)} className={mono} />
            </Field>
          </div>
          <div className="grid grid-cols-[1fr_90px] gap-3">
            <Field
              label="huntaway on that machine"
              hint="Absolute path: a release's huntaway, or apps/server/bin/huntaway in a checkout that has built ia-shim."
            >
              <Input value={bin} onChange={(e) => setBin(e.target.value)} placeholder="/home/you/huntaway/apps/server/bin/huntaway" className={mono} />
            </Field>
            <Field label="Host port">
              <Input value={port} onChange={(e) => setPort(e.target.value)} className={mono} />
            </Field>
          </div>
          <Field
            label="Start the host on that machine"
            hint="On Linux, this runs it as a user systemd service, started at boot (its page here can install one later too). Elsewhere, keep huntaway serve --host 127.0.0.1 running."
          >
            <CopyLine value={`${binPath} install-service --host 127.0.0.1 --port ${p}`} />
          </Field>
          <Field label="Add this line to ~/.ssh/authorized_keys on that machine" hint="The key can only run huntaway ssh-host and forward to the host's port.">
            <CopyLine value={line} />
          </Field>
          <SaveFooter
            className="space-y-4"
            error={sshAct.error ?? keyError}
            onCancel={onClose}
            submitLabel={sshAct.busy ? "Connecting…" : "Connect"}
            disabled={sshAct.busy || !target.includes("@")}
            onSubmit={() => void addSsh({ target: target.trim(), ssh_port: Number(sshPort) || 22, remote_port: p }).then((e) => Exit.isSuccess(e) && onClose())}
          />
        </div>
      ) : (
        <div className="space-y-4">
          <p className="text-[12.5px] text-muted">
            For a host that's already running and reachable from this board, e.g. over Tailscale. Get its token with <code>huntaway token</code> on that
            machine.
          </p>
          <Field label="URL">
            <Input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="http://buildbox:7879" className={mono} />
          </Field>
          <Field label="Token">
            <Input autoFocus={!!initialUrl} type="password" value={token} onChange={(e) => setToken(e.target.value)} className={mono} />
          </Field>
          <SaveFooter
            className="space-y-4"
            error={urlAct.error}
            onCancel={onClose}
            submitLabel="Add host"
            disabled={urlAct.busy || !token.trim() || url.length < 10}
            onSubmit={() => void addUrl({ url: url.trim(), token: token.trim() }).then((e) => Exit.isSuccess(e) && onClose())}
          />
        </div>
      )}
    </Modal>
  )
}

export function JoinModal({ onClose }: { onClose: () => void }) {
  const result = useAtomValue(hubJoinAtom(window.location.origin))
  const info = resultValue(result)
  const err = resultError(result)
  return (
    <Modal title="Connect hosts and boards" onClose={onClose} width="max-w-2xl">
      <div className="space-y-5 text-[12.5px] text-muted">
        <div className="space-y-2">
          <div className="font-medium text-fg">A host that can't be reached directly</div>
          <p>Run this on it. It dials out to this board, so it needs no open ports. Swap in an address it can reach this machine on.</p>
          <CopyLine value={info?.command ?? "…"} />
        </div>
        <div className="space-y-2">
          <div className="font-medium text-fg">Another board using this host</div>
          <p>In that board's Settings → Hosts → Add host, enter this machine's URL and token:</p>
          <CopyLine value={info?.host_token ?? "…"} secret />
        </div>
        {err && <div className="text-xs text-red-400">{err}</div>}
        <p className="text-faint">These tokens give full control of agents on this machine; share them only over a trusted network.</p>
      </div>
    </Modal>
  )
}

export function NearbyHosts({ onLink }: { onLink: (url: string) => void }) {
  const hosts = useBoard((s) => s.hosts)
  const result = useAtomValue(nearbyHostsAtom)
  const search = useAtomRefresh(nearbyHostsAtom)
  const found = resultValue(result)
  const err = resultError(result)
  const unlinked = (found?.hosts ?? []).filter((d) => !d.linked && !hosts.some((h) => (d.host_id && h.id === d.host_id) || h.url === d.url))
  const where = found?.tailscale ? "on this network or Tailscale" : "on this network"
  return (
    <div className="rounded-xl border border-line px-4 py-3">
      <div className="flex items-center gap-2">
        <Radar size={14} className="shrink-0 text-muted" />
        <div className="text-[12.5px] font-medium">Nearby hosts</div>
        <Help label="Nearby hosts" className="mr-auto">
          Hosts found {where}, or linked from the hosts linked here, that aren&apos;t on this board yet. A host answers when it listens beyond localhost (not{" "}
          <code>--host 127.0.0.1</code>); on Tailscale, one on its default port is found whatever its version.
        </Help>
        <Button size="sm" variant="ghost" disabled={result.waiting} onClick={search} title="Search again">
          {result.waiting ? <Loader2 size={12} className="animate-spin" /> : <RefreshCw size={12} />} {result.waiting ? "Searching…" : "Search again"}
        </Button>
      </div>
      {err ? (
        <div className="mt-1 text-xs text-red-400">Couldn't search: {err}</div>
      ) : found && unlinked.length === 0 ? (
        <div className="mt-1 text-[11.5px] text-faint">No other hosts found {where}, or linked from the hosts linked here.</div>
      ) : (
        <div className="mt-2 space-y-1.5">
          {unlinked.map((d) => (
            <div key={d.url} className="flex items-center gap-3 rounded-lg bg-panel px-3 py-2">
              <div className="min-w-0 flex-1">
                <div className="text-[12.5px] font-medium">{d.name}</div>
                <div className="truncate text-[11.5px] text-faint">
                  {d.via === "mesh" ? `Linked from ${d.through ?? "a linked host"}` : d.via === "tailscale" ? "Tailscale" : "LAN"} · {d.url}
                  {d.version ? ` · v${d.version}` : ""}
                </div>
              </div>
              <Button size="sm" onClick={() => onLink(d.url)}>
                Link
              </Button>
            </div>
          ))}
        </div>
      )}
    </div>
  )
}

export function ScratchHostRow() {
  const local = useBoard((s) => s.hosts.find((h) => h.local))
  const hosts = useBoard(useShallow((s) => s.hosts.filter((h) => !h.local && canRunAgents(h))))
  const picked = useBoard((s) => (local ? s.hostSettings[local.id]?.scratch_host : null)) ?? ""
  const [{ error: err }, updateSettings] = useMutation("host.updateSettings")
  if (!local || canRunAgents(local) || hosts.length === 0) return null
  return (
    <div className="rounded-xl border border-line px-4 py-3">
      <Field label="Scratch task host" help="This board can't run agents, so new scratch tasks (which are in no project) run on this host.">
        <Select
          value={picked}
          onChange={(id) => void updateSettings(local.id, { patch: { scratch_host: id ? LinkId.make(id) : null } })}
          className="h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none"
        >
          <option value="">Automatic (first available host)</option>
          {hosts.map((h) => (
            <option key={h.id} value={h.id}>
              {h.name}
            </option>
          ))}
          {picked && !hosts.some((h) => String(h.id) === String(picked)) && <option value={picked}>Unavailable host</option>}
        </Select>
      </Field>
      {err && <div className="mt-2 text-xs text-red-400">{err}</div>}
    </div>
  )
}
