import { useAtomValue } from "@effect/atom-react"
import { agentOf, mutate, query } from "@huntaway/client"
import { AgentConfigId, type Host, type Space, type SpaceView, type TeleportSite, type WipeAfter } from "@huntaway/contracts"
import { clsx } from "clsx"
import { type Effect, Exit } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import { ExternalLink, Import, KeyRound, Loader2, Monitor, Play, Plus, RefreshCw, ShieldAlert, Square, Trash2 } from "lucide-react"
import { useMemo, useState } from "react"
import { useBoard } from "../../state/board"
import { useAction } from "../../state/mutation"
import { Button, Modal, ModalFooter, resultError, resultValue, timeAgo, Toggle, useConfirm } from "../ui"
import { ErrBox, SaveFooter, selectClass, SelectField, SelectOpts, TextField } from "./parts"
import { SpaceSignInModal } from "./SiteSignIns"

const WIPE_OPTS: ReadonlyArray<readonly [WipeAfter, string]> = [
  ["never", "Don't wipe"],
  ["hour", "Wipe after 1 hour"],
  ["day", "Wipe after 1 day"],
]

export function HostSpaces({ host }: { host: Host }) {
  const hostId = host.id
  const [fast, setFast] = useState(false)
  const result = useAtomValue(query("spaces.status", hostId, undefined, { refresh: fast ? "2 seconds" : "15 seconds" }))
  const st = resultValue(result) ?? null
  const [creating, setCreating] = useState(false)
  const [viewing, setViewing] = useState<{ readonly space: Space; readonly view: SpaceView } | null>(null)
  const [signingIn, setSigningIn] = useState<Space | null>(null)
  const [bringing, setBringing] = useState<Space | null>(null)
  const [doing, setDoing] = useState<string | null>(null)
  const [action, run] = useAction()
  const confirm = useConfirm()
  const preparing = !!st?.spaces.some((s) => s.state === "preparing")
  if (preparing !== fast) setFast(preparing)
  if (!st) return null

  const act = <A, E>(what: string, change: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) => {
    setDoing(what)
    return run(change)
  }
  const busy = action.busy ? doing : null
  const err = action.error ?? resultError(result)

  return (
    <section>
      <div className="mb-1 flex items-center justify-between gap-2">
        <h2 className="text-[13px] font-semibold">Spaces</h2>
        {st.docker.available && (
          <Button size="sm" onClick={() => setCreating(true)}>
            <Plus size={13} /> New Space
          </Button>
        )}
      </div>
      <p className="mb-3 text-[12.5px] text-muted">Linux desktops in Docker with Cua Driver, Claude Code and Codex, that you watch and use from the board.</p>
      {!st.docker.available ? (
        <div className="text-[12.5px] text-muted">Docker isn&apos;t available on this host{st.docker.reason ? `: ${st.docker.reason}` : "."}</div>
      ) : st.spaces.length === 0 ? (
        <div className="text-[12.5px] text-faint">No Spaces yet. The first one pulls {st.base_image} (about 1.4 GB) and builds on it.</div>
      ) : (
        <div className="divide-y divide-line rounded-xl border border-line">
          {st.spaces.map((s) => (
            <div key={s.id} className="flex items-center gap-3 px-4 py-2.5 text-[12.5px]">
              <span
                className={clsx(
                  "h-1.5 w-1.5 shrink-0 rounded-full",
                  s.state === "running" ? "bg-emerald-400" : s.state === "preparing" ? "bg-amber-400" : s.state === "failed" ? "bg-red-400" : "bg-line-strong",
                )}
              />
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium text-fg">{s.name}</div>
                <div className={clsx("truncate", s.state === "failed" ? "text-red-300" : "text-muted")} title={s.detail ?? undefined}>
                  {s.state === "preparing" && <Loader2 size={11} className="mr-1 inline animate-spin" />}
                  {s.detail ?? s.state}
                  {s.state !== "preparing" && s.created_at ? ` · made ${timeAgo(s.created_at)}` : ""}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                {s.state === "running" && (
                  <>
                    <Button
                      size="sm"
                      disabled={!!busy}
                      onClick={() =>
                        void act(`open:${s.id}`, mutate("spaces.view", hostId, { id: s.id })).then((exit) => {
                          if (Exit.isSuccess(exit)) setViewing({ space: s, view: exit.value })
                        })
                      }
                    >
                      {busy === `open:${s.id}` ? <Loader2 size={12} className="animate-spin" /> : <Monitor size={12} />} Open
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      title="Sign in to a website in this Space with a saved site sign-in"
                      disabled={!!busy}
                      onClick={() => setSigningIn(s)}
                    >
                      <KeyRound size={12} /> Sign in
                    </Button>
                    {(s.claude_config_id || s.codex_config_id) && (
                      <Button
                        size="sm"
                        variant="ghost"
                        title="Copy the configs' sign-ins in again (they go in without refresh tokens, so they expire)"
                        disabled={!!busy}
                        onClick={() => void act(`sync:${s.id}`, mutate("spaces.syncAgents", hostId, { id: s.id }))}
                      >
                        {busy === `sync:${s.id}` ? <Loader2 size={12} className="animate-spin" /> : <RefreshCw size={12} />} Sign-ins
                      </Button>
                    )}
                    <Button
                      size="sm"
                      variant="ghost"
                      title="Bring your own sign-ins from a browser on this host into the Space"
                      disabled={!!busy}
                      onClick={() => setBringing(s)}
                    >
                      <Import size={12} /> Bring sign-ins
                    </Button>
                    <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => void act(`stop:${s.id}`, mutate("spaces.stop", hostId, { id: s.id }))}>
                      {busy === `stop:${s.id}` ? <Loader2 size={12} className="animate-spin" /> : <Square size={12} />} Stop
                    </Button>
                  </>
                )}
                {(s.state === "stopped" || s.state === "failed") && (
                  <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => void act(`start:${s.id}`, mutate("spaces.start", hostId, { id: s.id }))}>
                    {busy === `start:${s.id}` ? <Loader2 size={12} className="animate-spin" /> : <Play size={12} />} Start
                  </Button>
                )}
                <Button
                  size="sm"
                  variant="ghost"
                  title="Delete"
                  aria-label={`Delete ${s.name}`}
                  disabled={!!busy}
                  onClick={() =>
                    confirm.ask({
                      title: `Delete ${s.name}`,
                      body: `Delete the Space “${s.name}” and everything in it? This can't be undone.`,
                      action: "Delete",
                      danger: true,
                      onConfirm: () => act(`delete:${s.id}`, mutate("spaces.delete", hostId, { id: s.id })),
                    })
                  }
                >
                  <Trash2 size={12} />
                </Button>
              </div>
            </div>
          ))}
        </div>
      )}
      {st.docker.available && (
        <div className="mt-3">
          <Toggle
            checked={st.agent_tools}
            onChange={(v) => void act("agent-tools", mutate("spaces.setAgentTools", hostId, { enabled: v }))}
            label={<span>Let agents on this host make and use Spaces (from their next run)</span>}
          />
        </div>
      )}
      <ErrBox error={err} className="mt-2" />
      {creating && <NewSpaceModal hostId={hostId} onClose={() => setCreating(false)} />}
      {signingIn && <SpaceSignInModal hostId={hostId} space={signingIn} onClose={() => setSigningIn(null)} />}
      {viewing && <SpaceViewer host={host} space={viewing.space} view={viewing.view} onClose={() => setViewing(null)} />}
      {bringing && <BringSignInsModal host={hostId} space={bringing} onClose={() => setBringing(null)} />}
      {confirm.dialog}
    </section>
  )
}

function NewSpaceModal({ hostId, onClose }: { hostId: string; onClose: () => void }) {
  const configs = useBoard((s) => s.claudeConfigs).filter((c) => c.host_id === hostId)
  const claudes = configs.filter((c) => agentOf(c) === "claude")
  const codexes = configs.filter((c) => agentOf(c) === "codex")
  const [name, setName] = useState("")
  const [claude, setClaude] = useState(claudes[0]?.id ?? "")
  const [codex, setCodex] = useState(codexes[0]?.id ?? "")
  const [direct, setDirect] = useState(false)
  const [action, run] = useAction()
  const submit = () => {
    if (name.trim() === "" || action.busy) return
    void run(
      mutate("spaces.create", hostId, {
        name: name.trim(),
        claude_config_id: claude === "" ? null : AgentConfigId.make(claude),
        codex_config_id: codex === "" ? null : AgentConfigId.make(codex),
        direct,
      }),
    ).then((exit) => {
      if (Exit.isSuccess(exit)) onClose()
    })
  }
  return (
    <Modal title="New Space" onClose={onClose} onSubmit={submit}>
      <div className="space-y-4">
        <TextField label="Name" autoFocus value={name} placeholder="Browser tests" onValue={setName} />
        <SelectField
          label="Claude Code signed in as"
          value={claude}
          onChange={setClaude}
          options={[["", "Not signed in"], ...claudes.map((c) => [c.id, c.name] as const)]}
        />
        <SelectField
          label="Codex signed in as"
          value={codex}
          onChange={setCodex}
          options={[["", "Not signed in"], ...codexes.map((c) => [c.id, c.name] as const)]}
        />
        <Toggle checked={direct} onChange={setDirect} label={<span>Direct link: reachable on this host&apos;s network, not only through the board</span>} />
        <ErrBox error={action.error} />
      </div>
      <SaveFooter
        onCancel={onClose}
        submitLabel="Create"
        busy={action.busy}
        spin
        disabled={name.trim() === "" || action.busy}
        onSubmit={submit}
        className="mt-5"
      />
    </Modal>
  )
}

const hostAddress = (host: Host) => {
  if (host.local) return { origin: location.origin, hostname: location.hostname }
  const url = host.url ? URL.parse(host.url) : null
  return url ? { origin: url.origin, hostname: url.hostname } : { origin: null, hostname: host.name }
}

function SpaceViewer({ host, space, view, onClose }: { host: Host; space: Space; view: SpaceView; onClose: () => void }) {
  const at = hostAddress(host)
  const relay = at.origin ? `${at.origin}${view.relay_path}${view.fragment}` : null
  const direct = view.direct_port ? `http://${at.hostname}:${view.direct_port}/viewer/${view.fragment}` : null
  return (
    <Modal
      title={
        <span className="flex items-center gap-3">
          {space.name}
          {relay && (
            <a className="flex items-center gap-1 text-[12px] font-normal text-accent hover:underline" href={relay} target="_blank" rel="noreferrer">
              <ExternalLink size={12} /> New window
            </a>
          )}
          {direct && (
            <a
              className="flex items-center gap-1 text-[12px] font-normal text-accent hover:underline"
              href={direct}
              target="_blank"
              rel="noreferrer"
              title="Straight from the Space's container, not through the board's server"
            >
              <ExternalLink size={12} /> Direct
            </a>
          )}
        </span>
      }
      onClose={onClose}
      width="max-w-[min(96vw,1600px)]"
    >
      {host.local && relay ? (
        <iframe
          title={`${space.name}'s desktop`}
          src={relay}
          className="h-[78vh] w-full rounded-md border border-line bg-black"
          allow="clipboard-read; clipboard-write; fullscreen; keyboard-map; microphone"
          sandbox="allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock"
        />
      ) : (
        <div className="text-[12.5px] text-muted">This host&apos;s desktop opens in its own window: use New window{direct ? " or Direct" : ""} above.</div>
      )}
    </Modal>
  )
}

function BringSignInsModal({ host, space, onClose }: { host: string; space: Space; onClose: () => void }) {
  const sourcesResult = useAtomValue(query("teleport.sources", host, undefined))
  const sources = resultValue(sourcesResult) ?? null
  const sourcesError = resultError(sourcesResult)
  const [browser, setBrowser] = useState<string | null>(null)
  const source = sources?.find((s) => s.key === (browser ?? sources[0]?.key)) ?? null
  const [profile, setProfile] = useState<string | null>(null)
  const chosenProfile = source?.profiles.find((p) => p.id === (profile ?? source.profiles[0]?.id)) ?? source?.profiles[0] ?? null

  return (
    <Modal title={`Bring sign-ins into ${space.name}`} onClose={onClose} width="max-w-lg">
      <p className="mb-3 text-[12.5px] text-muted">
        Copy cookies and local storage for the sites you pick from a browser on this host into the Space, so its browser starts out signed in. Saved passwords
        aren&apos;t moved. Anything that controls the Space can use these sessions.
      </p>
      {sourcesError ? (
        <ErrBox error={sourcesError} />
      ) : sources === null ? (
        <div className="text-[12.5px] text-faint">Looking for browsers…</div>
      ) : sources.length === 0 ? (
        <div className="text-[12.5px] text-faint">No Chrome, Chromium or Firefox profile found on this host.</div>
      ) : (
        <div className="space-y-3">
          <div className="flex gap-2">
            <label className="flex-1">
              <div className="mb-1 text-[11px] font-medium tracking-wide text-faint uppercase">Browser</div>
              <SelectOpts
                value={source?.key ?? ""}
                onChange={(v) => {
                  setBrowser(v)
                  setProfile(null)
                }}
                options={sources.map((s) => [s.key, s.label])}
              />
            </label>
            <label className="flex-1">
              <div className="mb-1 text-[11px] font-medium tracking-wide text-faint uppercase">Profile</div>
              <SelectOpts value={chosenProfile?.id ?? ""} onChange={setProfile} options={(source?.profiles ?? []).map((p) => [p.id, p.label])} />
            </label>
          </div>
          {source && chosenProfile && (
            <SitePicker key={`${source.key}/${chosenProfile.id}`} host={host} space={space} browser={source.key} profile={chosenProfile.id} onClose={onClose} />
          )}
        </div>
      )}
      <ImportsList host={host} space={space} />
    </Modal>
  )
}

function SitePicker({ host, space, browser, profile, onClose }: { host: string; space: Space; browser: string; profile: string; onClose: () => void }) {
  const sitesResult = useAtomValue(query("teleport.sites", host, { browser, profile }))
  const sitesError = resultError(sitesResult)
  const sites: ReadonlyArray<TeleportSite> | null = resultValue(sitesResult)?.sites ?? null
  const [picked, setPicked] = useState<ReadonlyArray<string> | null>(null)
  const [wipe, setWipe] = useState<WipeAfter>("never")
  const [action, run] = useAction()
  const defaults = useMemo(() => new Set((sites ?? []).filter((s) => s.signed_in).map((s) => s.site)), [sites])
  const chosen = picked === null ? defaults : new Set(picked)
  const toggle = (site: string) => {
    const next = new Set(chosen)
    if (next.has(site)) next.delete(site)
    else next.add(site)
    setPicked([...next])
  }
  const submit = () => {
    if (chosen.size === 0 || action.busy) return
    void run(mutate("teleport.bring", host, { id: space.id, browser, profile, sites: [...chosen], wipe_after: wipe })).then((exit) => {
      if (Exit.isSuccess(exit)) onClose()
    })
  }
  if (sitesError) return <ErrBox error={sitesError} />
  if (sites === null) return <div className="text-[12.5px] text-faint">Reading sites…</div>
  if (sites.length === 0) return <div className="text-[12.5px] text-faint">This profile has no cookies to bring.</div>
  return (
    <div className="space-y-3">
      <div className="max-h-64 divide-y divide-line overflow-auto rounded-lg border border-line">
        {sites.map((s) => (
          <label key={s.site} className="flex cursor-pointer items-center gap-2.5 px-3 py-1.5 text-[12.5px] hover:bg-panel">
            <input type="checkbox" className="accent-accent" checked={chosen.has(s.site)} onChange={() => toggle(s.site)} />
            <span className="min-w-0 flex-1 truncate font-medium text-fg">{s.site}</span>
            {s.identity_provider && (
              <span
                className="flex shrink-0 items-center gap-1 text-[11px] text-amber-400"
                title="An identity provider: bringing it can hand over the account it signs you into."
              >
                <ShieldAlert size={12} /> identity
              </span>
            )}
            <span className="shrink-0 text-[11px] text-faint">
              {s.cookie_count} cookie{s.cookie_count === 1 ? "" : "s"}
              {s.storage_count > 0 ? ` · ${s.storage_count} storage` : ""}
            </span>
          </label>
        ))}
      </div>
      <ErrBox error={action.error} />
      <ModalFooter className="flex items-center justify-between gap-2">
        <SelectOpts
          className={`${selectClass} w-auto`}
          value={wipe}
          onChange={(v) => setWipe(WIPE_OPTS.find(([w]) => w === v)?.[0] ?? "never")}
          options={WIPE_OPTS}
        />
        <Button disabled={chosen.size === 0 || action.busy} onClick={submit}>
          {action.busy && <Loader2 size={12} className="animate-spin" />} Bring {chosen.size > 0 ? `${chosen.size} site${chosen.size === 1 ? "" : "s"}` : ""}
        </Button>
      </ModalFooter>
    </div>
  )
}

function ImportsList({ host, space }: { host: string; space: Space }) {
  const imports = resultValue(useAtomValue(query("teleport.imports", host, { id: space.id }))) ?? []
  const [action, run] = useAction()
  const [doing, setDoing] = useState<string | null>(null)
  if (imports.length === 0) return null
  return (
    <div className="mt-5 border-t border-line pt-3">
      <div className="mb-1.5 text-[11px] font-medium tracking-wide text-faint uppercase">Brought in</div>
      <div className="divide-y divide-line rounded-lg border border-line">
        {imports.map((im) => (
          <div key={im.import_id} className="flex items-center gap-2 px-3 py-1.5 text-[12.5px]">
            <div className="min-w-0 flex-1">
              <div className="truncate text-fg">{im.label}</div>
              <div className="truncate text-[11px] text-faint">
                {im.site_count} site{im.site_count === 1 ? "" : "s"} · {timeAgo(im.created_at)}
                {im.expires_at ? ` · wipes ${timeAgo(im.expires_at)}` : ""}
              </div>
            </div>
            <Button
              size="sm"
              variant="ghost"
              title="Remove these sign-ins from the Space"
              disabled={action.busy}
              onClick={() => {
                setDoing(im.import_id)
                void run(mutate("teleport.remove", host, { import_id: im.import_id }))
              }}
            >
              {action.busy && doing === im.import_id ? <Loader2 size={12} className="animate-spin" /> : <Trash2 size={12} />}
            </Button>
          </div>
        ))}
      </div>
      <ErrBox error={action.error} className="mt-2" />
    </div>
  )
}
