import { mutate, query } from "@huntaway/client"
import type { ReleaseStatus } from "@huntaway/contracts"
import { Effect, Exit } from "effect"
import { Atom } from "effect/reactivity"
import { Copy, Download, Loader2, RefreshCw, RotateCw, Undo2 } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { useAction, useMutation } from "../../../state/mutation"
import { after } from "../../../state/timers"
import { Button, copyText, errorText, localeTimeString, Modal, timeAgo, Toggle } from "../../ui"
import { compareVersions } from "../versions"
import { mb, PHASES, RestartModal, RunningServer, stagedRelease, useServerStatus } from "./RestartModal"

function ProgressBar({ label, share }: { label: string; share: number | null }) {
  return (
    <div className="space-y-1">
      <div className="flex items-center gap-2">
        <Loader2 size={12} className="animate-spin text-accent" />
        {label}
      </div>
      {share !== null && (
        <div className="h-1 w-full max-w-sm overflow-hidden rounded-full bg-line">
          <div className="h-full rounded-full bg-accent" style={{ width: `${share * 100}%` }} />
        </div>
      )}
    </div>
  )
}

export function Releases({ hostId: host, release, onRollback }: { hostId: string; release: ReleaseStatus; onRollback: () => void }) {
  const [checkState, checkRelease] = useMutation("admin.checkRelease")
  const [toggleState, run] = useAction()
  const [last, setLast] = useState<"check" | "toggle">("check")
  const [prereleases, setPrereleases] = useState<boolean | null>(null)
  const err = last === "check" ? checkState.error : toggleState.error
  const latest = release.latest
  const d = release.download
  const togglePrereleases = (on: boolean) => {
    setPrereleases(on)
    setLast("toggle")
    void run(
      Effect.gen(function* () {
        yield* mutate("host.updateSettings", host, { patch: { release_prereleases: on } })
        yield* Atom.getResult(query("admin.status", host, undefined), { suspendOnWaiting: true }).pipe(Effect.ignore)
      }),
    ).then(() => setPrereleases(null))
  }
  return (
    <div className="mt-3 space-y-2 rounded-xl border border-line p-4 text-[12.5px] text-muted">
      <div className="flex items-start justify-between gap-3">
        <div className="space-y-1.5">
          <div>
            {latest ? (
              <>
                Latest release on <span className="font-mono">{release.repo}</span>:{" "}
                <a href={latest.url} target="_blank" rel="noreferrer" className="font-mono text-fg hover:underline">
                  v{latest.version}
                </a>
                {latest.prerelease && " (prerelease)"}
                {latest.published_at && `, published ${timeAgo(latest.published_at)}`}
                {!latest.newer && (compareVersions(latest.version, release.running) === 0 ? ", which this server runs" : ", older than this server")}
              </>
            ) : release.checked_at ? (
              <>
                No release on <span className="font-mono">{release.repo}</span> has a server for this platform
                {release.prereleases ? "" : " (not counting prereleases)"}
              </>
            ) : (
              <>
                Releases on <span className="font-mono">{release.repo}</span>
              </>
            )}
          </div>
          <div>{release.checked_at ? `Checked ${timeAgo(release.checked_at)}` : "Not checked yet"}</div>
        </div>
        <Button size="sm" onClick={() => !checkState.busy && (setLast("check"), void checkRelease(host, undefined))} disabled={checkState.busy}>
          {checkState.busy ? <Loader2 size={13} className="animate-spin" /> : <RefreshCw size={13} />} Check now
        </Button>
      </div>
      {release.error && (
        <div className="font-mono text-[11.5px] text-red-300">
          {release.error}
          {release.rate_limit_reset && (
            <div className="font-sans text-muted">
              GitHub&apos;s rate limit resets at {localeTimeString(release.rate_limit_reset, { hour: "numeric", minute: "2-digit" }, [])}.
            </div>
          )}
        </div>
      )}
      {d &&
        (d.phase === "failed" ? (
          <div className="text-red-300">
            Downloading v{d.version} failed{d.error ? `: ${d.error}` : ""}. It&apos;s tried again on the next check.
          </div>
        ) : (
          <ProgressBar
            label={
              d.phase === "downloading"
                ? `Downloading v${d.version} in the background: ${mb(d.bytes)}${d.total ? ` of ${mb(d.total)}` : ""}`
                : d.phase === "verifying"
                  ? `Checking the download of v${d.version}…`
                  : `Unpacking v${d.version} and checking that it runs…`
            }
            share={d.phase === "downloading" && d.total ? Math.min(1, d.bytes / d.total) : null}
          />
        ))}
      {release.staged && compareVersions(release.staged, release.running) > 0 && (
        <div className="text-fg">v{release.staged} is downloaded and checked: Update restarts the server on it.</div>
      )}
      {release.bad.length > 0 && (
        <div>
          Not offered again (rolled back from, or didn&apos;t start): <span className="font-mono">{release.bad.map((v) => `v${v}`).join(", ")}</span>
        </div>
      )}
      {err && <div className="text-red-400">{err}</div>}
      <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
        <Toggle checked={prereleases ?? release.prereleases} onChange={togglePrereleases} label="Include prereleases" />
        {release.rollback_to && (
          <Button size="sm" onClick={onRollback}>
            <Undo2 size={13} /> Roll back to {release.rollback_to === "bundled" ? "the bundled version" : `v${release.rollback_to}`}
          </Button>
        )}
      </div>
    </div>
  )
}

type ShellUpdateKind = "appimage" | "pacman"
interface ShellUpdateProgress {
  readonly phase: "checking" | "downloading" | "installing" | "restarting"
  readonly version?: string | undefined
  readonly bytes?: number | undefined
  readonly total?: number | undefined
}

function shellUpdater(): { kind: ShellUpdateKind | null; update: ((onProgress: (p: ShellUpdateProgress) => void) => Promise<unknown>) | null } {
  const bridge: unknown = Reflect.get(window, "huntawayDesktop")
  if (typeof bridge !== "object" || bridge === null) return { kind: null, update: null }
  const kindOf: unknown = Reflect.get(bridge, "shellUpdateKind")
  const kind: unknown = typeof kindOf === "function" ? Reflect.apply(kindOf, bridge, []) : null
  const updateShell: unknown = Reflect.get(bridge, "updateShell")
  return {
    kind: kind === "appimage" || kind === "pacman" ? kind : null,
    update: typeof updateShell === "function" ? (onProgress) => Promise.resolve<unknown>(Reflect.apply(updateShell, bridge, [onProgress])) : null,
  }
}

export function ShellNotice({ release, remote }: { release: ReleaseStatus; remote?: boolean | undefined }) {
  const shell = release.shell
  const pkg = shell?.package
  const latest = release.latest
  const [desktop] = useState(shellUpdater)
  const updateShell = !remote && desktop.kind && desktop.kind === shell?.install && pkg ? desktop.update : null
  const [progress, setProgress] = useState<ShellUpdateProgress | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  useEffect(() => (copied ? after("1.5 seconds", () => setCopied(false)) : undefined), [copied])
  if (!shell) return null
  const command = shell.install === "pacman" && pkg ? `sudo pacman -U ${pkg.url}` : null
  const page = latest && (
    <a href={latest.url} target="_blank" rel="noreferrer" className="text-accent hover:underline">
      the release&apos;s page
    </a>
  )
  const pv = progress?.version ? `v${progress.version}` : "the new app"
  return (
    <div className="mt-3 space-y-2 rounded-xl border border-accent/30 bg-accent/[0.06] p-4 text-[12.5px] text-muted">
      <div className="flex items-start justify-between gap-3">
        <div>
          <div className="font-medium text-fg">The desktop app {remote ? "on this host " : ""}has an update</div>
          <div>
            {latest ? `v${latest.version}` : "The latest release"} comes with a new version of the app itself
            {shell.version && ` (this one is v${shell.version})`}, which
            {updateShell ? " the app can install itself." : remote ? " that host's app installs from its own Settings → Server." : " the board can't install."}
          </div>
        </div>
        {updateShell && (
          <Button
            size="sm"
            variant="primary"
            disabled={!!progress}
            onClick={() => {
              setProgress({ phase: "checking" })
              setErr(null)
              updateShell(setProgress).catch((e: unknown) => {
                setProgress(null)
                setErr(errorText(e))
              })
            }}
          >
            {progress ? <Loader2 size={13} className="animate-spin" /> : <Download size={13} />} {desktop.kind === "pacman" ? "Install" : "Update app"}
          </Button>
        )}
      </div>
      {progress && (
        <ProgressBar
          label={
            progress.phase === "checking"
              ? "Looking up the latest release…"
              : progress.phase === "downloading"
                ? `Downloading ${pv}: ${mb(progress.bytes ?? 0)}${progress.total ? ` of ${mb(progress.total)}` : ""}`
                : progress.phase === "installing"
                  ? `Installing ${pv}: enter your password when the system asks for it`
                  : `${desktop.kind === "appimage" ? "Replaced the AppImage" : `Installed ${pv}`}. Restarting the app…`
          }
          share={progress.phase === "downloading" && progress.total ? Math.min(1, (progress.bytes ?? 0) / progress.total) : null}
        />
      )}
      {command ? (
        <div>
          <div className="mb-1">{updateShell ? "Or install" : "Install"} its package with:</div>
          <div className="flex items-center gap-2 rounded-md border border-line bg-[#0c0c10] py-1.5 pr-1.5 pl-2.5">
            <code className="min-w-0 flex-1 font-mono text-[11.5px] break-all text-[#b9b9c8]">{command}</code>
            <Button size="sm" variant="ghost" title="Copy the command" onClick={() => (copyText(command), setCopied(true))}>
              <Copy size={12} /> {copied ? "Copied" : "Copy"}
            </Button>
          </div>
        </div>
      ) : shell.install === "appimage" && pkg ? (
        <div>
          {updateShell && "Or "}
          <a href={pkg.url} target="_blank" rel="noreferrer" className="text-accent hover:underline">
            {updateShell ? "download" : "Download"} the new AppImage
          </a>{" "}
          and put it in place of <span className="font-mono">{shell.path ?? "this one"}</span>.
        </div>
      ) : shell.install === "mac" ? (
        <div>Download the dmg from {page ?? "the latest release"} and open it, then drag Huntaway to Applications.</div>
      ) : (
        <div>Download it from {page ?? "the latest release"}.</div>
      )}
      {err && <div className="whitespace-pre-wrap text-red-400">{err}</div>}
    </div>
  )
}

export function RemoteServer({ hostId }: { hostId: string }) {
  const [watching, setWatching] = useState<string | null>(null)
  const [downloading, setDownloading] = useState(false)
  const { status, down } = useServerStatus(hostId, watching ? "1.5 seconds" : downloading ? "3 seconds" : "10 seconds")
  const [asking, setAsking] = useState<"restart" | "release" | "rollback" | null>(null)
  const logRef = useRef<HTMLPreElement>(null)
  const nowDownloading = !!status?.release?.download && status.release.download.phase !== "failed"
  if (nowDownloading !== downloading) setDownloading(nowDownloading)
  if (watching && status && (status.boot_id !== watching || status.restart?.phase === "failed")) setWatching(null)
  const job = status?.restart
  const log = job?.log
  useEffect(() => {
    if (logRef.current && log) logRef.current.scrollTop = logRef.current.scrollHeight
  }, [log])
  const busy = !!watching
  const release = status?.release
  const staged = stagedRelease(status)
  return (
    <section>
      <div className="mb-3 flex items-center justify-between">
        <h2 className="text-[13px] font-semibold">Server</h2>
        <div className="flex gap-2">
          {staged && (
            <Button size="sm" variant="primary" disabled={busy} onClick={() => setAsking("release")}>
              <Download size={13} /> Update to v{staged}
            </Button>
          )}
          <Button size="sm" disabled={!status || busy} onClick={() => setAsking("restart")}>
            <RotateCw size={13} /> {status?.source_dir ? <>Rebuild &amp; restart</> : "Restart"}
          </Button>
        </div>
      </div>
      <div className="space-y-2 rounded-xl border border-line p-4 text-[12.5px] text-muted">
        {status ? (
          <>
            <RunningServer status={status} />
            {status.source_dir ? (
              <div>
                Builds from <span className="font-mono">{status.source_dir}</span>
                {status.source_branch && (
                  <>
                    {" "}
                    on <span className="font-mono">{status.source_branch}</span>
                  </>
                )}
                {status.new_commits?.length ? <span className="text-accent">, {status.new_commits.length} new commit(s) there</span> : null}
              </div>
            ) : (
              !release && <div>Not running from a source checkout, so it can restart but not rebuild.</div>
            )}
            <div>Agents keep running through a restart.</div>
          </>
        ) : (
          <div>{down ? "It doesn't answer." : "Loading…"}</div>
        )}
        {busy && (
          <div className="flex items-center gap-2 pt-1 text-fg">
            <Loader2 size={14} className="animate-spin text-accent" />
            {down ? "Restarting, waiting for it to come back…" : (PHASES[job?.phase ?? "starting"] ?? job?.phase)}
          </div>
        )}
        {job?.phase === "failed" && <div className="rounded bg-red-500/10 p-2 font-mono text-[11.5px] whitespace-pre-wrap text-red-300">{job.error}</div>}
        {(busy || job?.phase === "failed") && log && (
          <pre
            ref={logRef}
            className="h-48 overflow-auto rounded-md border border-line bg-[#0c0c10] p-2 font-mono text-[11px] whitespace-pre-wrap text-[#b9b9c8]"
          >
            {log}
          </pre>
        )}
      </div>
      {status && release && <Releases hostId={hostId} release={release} onRollback={() => setAsking("rollback")} />}
      {release?.shell?.outdated && <ShellNotice release={release} remote />}
      {asking && status && (
        <RestartModal
          status={status}
          hostId={hostId}
          release={asking === "release" ? "update" : asking === "rollback" ? "rollback" : undefined}
          onStarted={() => setWatching(status.boot_id)}
          onClose={() => setAsking(null)}
        />
      )}
    </section>
  )
}

export function HostService({ hostId }: { hostId: string }) {
  const [watching, setWatching] = useState<string | null>(null)
  const { status } = useServerStatus(hostId, watching ? "1.5 seconds" : "30 seconds")
  const [asking, setAsking] = useState(false)
  const [{ error: err }, installService] = useMutation("admin.installService")
  if (watching && status && (status.boot_id !== watching || status.restart?.phase === "failed")) setWatching(null)
  const svc = status?.service
  if (!status || !svc) return null
  const failed = !watching && status.restart?.phase === "failed" ? status.restart : null
  const install = () => {
    const boot = status.boot_id
    void installService(hostId, undefined).then((exit) => Exit.isSuccess(exit) && (setWatching(boot), setAsking(false)))
  }
  return (
    <section>
      <div className="mb-1 flex items-center justify-between">
        <h2 className="text-[13px] font-semibold">Service</h2>
        {!svc.running && !svc.other && (
          <Button size="sm" disabled={!!watching} onClick={() => setAsking(true)}>
            {svc.installed ? "Restart under the service" : "Install service"}
          </Button>
        )}
      </div>
      <div className="space-y-1 text-[12.5px] text-muted">
        {svc.running ? (
          <div>
            Runs as the user service <span className="font-mono text-fg">{svc.unit}</span>
            {svc.enabled ? (svc.linger ? ", started at boot." : `, started when ${svc.user} logs in.`) : ", which isn't enabled."}
          </div>
        ) : svc.other ? (
          <div>
            Runs as the systemd service <span className="font-mono text-fg">{svc.other}</span>, which keeps it running.
          </div>
        ) : svc.installed ? (
          <div>
            <span className="font-mono text-fg">{svc.unit}</span> is installed, but this server was started some other way. Restart it under the service to have
            systemd keep it running.
          </div>
        ) : (
          <div>Run this host as a user systemd service, so it starts at boot and comes back if it stops. A hub that links it over SSH needs it running.</div>
        )}
        {svc.running && !svc.linger && (
          <div>
            Lingering is off for {svc.user}: <span className="font-mono">sudo loginctl enable-linger {svc.user}</span> on that machine starts it at boot.
          </div>
        )}
        {watching && (
          <div className="flex items-center gap-2 pt-1 text-fg">
            <Loader2 size={14} className="animate-spin text-accent" /> Restarting under {svc.unit}…
          </div>
        )}
        {failed && <div className="rounded bg-red-500/10 p-2 font-mono text-[11.5px] whitespace-pre-wrap text-red-300">{failed.error}</div>}
      </div>
      {asking && (
        <Modal title={svc.installed ? `Restart under ${svc.unit}` : "Install service"} onClose={() => setAsking(false)}>
          <div className="space-y-3 text-[12.5px] text-muted">
            <p>
              This writes <span className="font-mono break-all text-fg">{svc.path}</span> to run this server with the flags and settings it has now, enables it,
              turns lingering on for {svc.user} (so it starts at boot), and restarts the host under it.
            </p>
            <p>Agents keep running through the restart, and stopping or restarting the service later leaves them running too.</p>
            {err && <div className="rounded bg-red-500/10 p-2 text-[12px] whitespace-pre-wrap text-red-300">{err}</div>}
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setAsking(false)}>
                Cancel
              </Button>
              <Button variant="primary" onClick={install}>
                {svc.installed ? "Restart under it" : "Install & restart"}
              </Button>
            </div>
          </div>
        </Modal>
      )}
    </section>
  )
}
