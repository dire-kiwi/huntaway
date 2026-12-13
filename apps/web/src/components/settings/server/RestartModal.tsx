import { useAtomValue } from "@effect/atom-react"
import { mutate, query, type QueryResult, type RestartState } from "@huntaway/client"
import type { HostInfo, ReleaseStatus, ServerStatus } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Effect, Exit, type Duration } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { Check, CircleAlert, ExternalLink, GitCommitHorizontal, Loader2, RotateCw, Undo2 } from "lucide-react"
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react"
import { useBoard } from "../../../state/board"
import { useAction } from "../../../state/mutation"
import { after } from "../../../state/timers"
import { Markdown } from "../../task/thread/Markdown"
import { Button, Modal, ModalFooter, resultValue, timeAgo, Toggle } from "../../ui"
import { compareVersions } from "../versions"

export const PHASES: Record<string, string> = {
  starting: "Starting…",
  building_ui: "Building the UI…",
  building_server: "Building the server…",
  downloading: "Downloading the release…",
  verifying: "Checking the download…",
  installing: "Installing the release…",
  restarting: "Restarting…",
  failed: "Restart failed",
}
export const short = (sha?: string | null): string => (sha ? sha.slice(0, 7) : "unknown")
export const mb = (bytes: number): string => `${(bytes / 1e6).toFixed(1)} MB`
export const stagedRelease = (status: ServerStatus | null): string | null => {
  const r = status?.release
  return r?.staged && compareVersions(r.staged, r.running) > 0 ? r.staged : null
}
const noStatus: Atom.Atom<QueryResult<"admin.status">> = Atom.make<QueryResult<"admin.status">>(AsyncResult.initial())
export function useServerStatus(
  host: string | null,
  every: Duration.Input,
  options?: { readonly focus?: boolean | undefined },
): { status: ServerStatus | null; down: boolean } {
  const result = useAtomValue(host ? query("admin.status", host, undefined, { refresh: every, focus: options?.focus }) : noStatus)
  const current = resultValue(result)
  const [last, setLast] = useState<{ readonly host: string; readonly status: ServerStatus } | null>(null)
  if (host && current && (last?.host !== host || last.status !== current)) setLast({ host, status: current })
  const status = current ?? (last?.host === host ? last.status : null)
  return { status, down: AsyncResult.isFailure(result) || (!current && status !== null) }
}
const installName = (shell: NonNullable<ReleaseStatus["shell"]>): string => {
  const kind = { pacman: "pacman package", appimage: "AppImage", mac: "macOS app" }[shell.install] ?? "installed by hand"
  return shell.path ? `${kind}, ${shell.path}` : kind
}
export function RunningServer({ status, info }: { status: ServerStatus; info?: HostInfo | null | undefined }) {
  const release = status.release
  return (
    <>
      <div>
        Running{" "}
        {release ? (
          <>
            <span className="font-mono text-fg">v{release.running}</span>
            {status.running_commit && <span className="font-mono"> ({short(status.running_commit)})</span>}
          </>
        ) : (
          <>
            <span className="font-mono text-fg">v{status.version}</span> at <span className="font-mono text-fg">{short(status.running_commit)}</span>
          </>
        )}
        {info && (
          <>
            {" "}
            on <span className="font-mono">{info.hostname}</span>
          </>
        )}
        , started {timeAgo(status.started_at)}
        {info?.read_only && <span className="text-accent">, read only (a rehearsal over an imported copy of the old board)</span>}
      </div>
      {release?.exe && (
        <div>
          From <span className="font-mono break-all">{release.exe}</span>
        </div>
      )}
      {release?.shell && (
        <div>
          Started by the desktop app{release.shell.version && ` v${release.shell.version}`} ({installName(release.shell)})
        </div>
      )}
      {info && (
        <div>
          Data folder <span className="font-mono">{info.data_dir}</span>
        </div>
      )}
    </>
  )
}
function Warning({ children }: { children: ReactNode }) {
  return (
    <div className="flex gap-2 rounded-md bg-st-attention/[0.08] px-3 py-2 text-[12.5px] text-amber-200/90">
      <CircleAlert size={14} className="mt-0.5 shrink-0" />
      <div>{children}</div>
    </div>
  )
}

const NOT_BACK =
  "The server didn't come back within 2 minutes. This dialog keeps waiting, and the board reloads once it's back; if it doesn't come back, check its logs."
const STARTING: RestartState = { phase: "starting", error: null, log: [] }
type RestartKind = "release" | "update" | "rebuild" | "restart"
interface ServerStartStep {
  readonly step: string
  readonly detail: string | null
  readonly share: number | null
}

const RESTART_STEPS = [
  { key: "restarting", label: "Stop" },
  { key: "waiting", label: "Start again" },
]
const stepsOf = (kind: RestartKind) =>
  kind === "release"
    ? [{ key: "downloading", label: "Download" }, { key: "verifying", label: "Check" }, { key: "installing", label: "Install" }, ...RESTART_STEPS]
    : kind === "update"
      ? [
          { key: "starting", label: "Fetch" },
          { key: "building_ui", label: "Build the UI" },
          { key: "building_server", label: "Build the server" },
          ...RESTART_STEPS,
        ]
      : kind === "rebuild"
        ? [{ key: "building_ui", label: "Build the UI" }, { key: "building_server", label: "Build the server" }, ...RESTART_STEPS]
        : RESTART_STEPS

const stepFrom = (u: unknown): ServerStartStep | null => {
  if (typeof u !== "object" || u === null) return null
  const [step, detail, share]: unknown[] = [Reflect.get(u, "step"), Reflect.get(u, "detail"), Reflect.get(u, "share")]
  return typeof step === "string"
    ? { step, detail: typeof detail === "string" ? detail : null, share: typeof share === "number" && Number.isFinite(share) ? share : null }
    : null
}

function useServerStartProgress(active: boolean): ServerStartStep | null {
  const [step, setStep] = useState<ServerStartStep | null>(null)
  useEffect(() => {
    if (!active) return undefined
    const bridge: unknown = Reflect.get(window, "huntawayDesktop")
    const on: unknown = typeof bridge === "object" && bridge !== null ? Reflect.get(bridge, "onServerProgress") : undefined
    if (typeof on !== "function") return undefined
    const stop: unknown = Reflect.apply(on, bridge, [(p: unknown) => setStep(stepFrom(p))])
    return () => {
      if (typeof stop === "function") Reflect.apply(stop, undefined, [])
    }
  }, [active])
  return active ? step : null
}

function describeStep(key: string, kind: RestartKind, job: RestartState, version: string | null, server: ServerStartStep | null, back: boolean) {
  const v = version ? `v${version}` : "the release"
  const dl = job.download ?? null
  switch (key) {
    case "starting":
      return { what: kind === "update" ? "Fetching the update…" : "Starting…", detail: null, share: null }
    case "downloading":
      return {
        what: `Downloading ${v}…`,
        detail: dl ? `${mb(dl.bytes)}${dl.total ? ` of ${mb(dl.total)}` : ""}` : null,
        share: dl?.total ? Math.min(1, dl.bytes / dl.total) : null,
      }
    case "verifying":
      return { what: "Checking the download…", detail: "Its sha256, and what it holds", share: null }
    case "installing":
      return { what: `Installing ${v}…`, detail: "Unpacking it, and checking that it runs", share: null }
    case "building_ui":
      return { what: "Building the UI…", detail: null, share: null }
    case "building_server":
      return { what: "Building the server…", detail: null, share: null }
    case "restarting":
      return { what: "Stopping the server…", detail: "Agents keep running, and the new server picks them back up.", share: null }
    default:
      if (back) return { what: "The server is back. Reloading the board…", detail: null, share: 1 }
      if (server) return { what: `${server.step}…`, detail: server.detail, share: server.share }
      return { what: kind === "release" ? `Starting ${v}…` : "Waiting for the server to come back…", detail: null, share: null }
  }
}

function RestartProgress(p: { kind: RestartKind; job: RestartState; version: string | null; server: ServerStartStep | null; down: boolean; back: boolean }) {
  const steps = stepsOf(p.kind)
  const restarting = p.job.phase === "restarting"
  const key = restarting ? (p.down || p.back || p.server ? "waiting" : "restarting") : p.job.phase
  const at = Math.max(
    0,
    steps.findIndex((s) => s.key === key),
  )
  const now = describeStep(key, p.kind, p.job, p.version, p.server, p.back)
  const overall = Math.round(((at + (now.share ?? 0)) / steps.length) * 100)
  return (
    <div className="space-y-3">
      <div>
        <div className="font-medium text-fg" role="status" aria-live="polite">
          {now.what}
        </div>
        <div className="min-h-[1.5em] text-[12.5px] text-muted">{now.detail}</div>
      </div>
      <div className="flex gap-1" role="progressbar" aria-label="Restart progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={overall}>
        {steps.map((s, i) => (
          <div key={s.key} className="relative h-1.5 flex-1 overflow-hidden rounded-full bg-line">
            {i < at && <div className="absolute inset-0 rounded-full bg-accent" />}
            {i === at &&
              (now.share !== null ? (
                <div className="absolute inset-y-0 left-0 rounded-full bg-accent transition-[width] duration-300" style={{ width: `${now.share * 100}%` }} />
              ) : (
                <div className="animate-progress-slide absolute inset-y-0 w-2/5 rounded-full bg-accent" />
              ))}
          </div>
        ))}
      </div>
      <ol className="flex gap-1 text-[11.5px]">
        {steps.map((s, i) => (
          <li key={s.key} className={clsx("flex flex-1 items-center gap-1", i < at ? "text-muted" : i === at ? "text-fg" : "text-faint")}>
            {i < at && <Check size={11} className="text-accent" />}
            {s.label}
          </li>
        ))}
      </ol>
      {restarting && (
        <p className="text-[12.5px] text-muted">
          This can take a minute, longer on a big board, whose database is backed up before a new version changes it. Please wait, and don&apos;t reload or
          close this window: the board reloads by itself once the server is back.
        </p>
      )}
    </div>
  )
}

export function RestartModal(p: {
  status: ServerStatus
  update?: boolean | undefined
  release?: "update" | "rollback" | undefined
  hostId?: string | undefined
  onStarted?: (() => void) | undefined
  onClose: () => void
}) {
  const { status, update, release, hostId, onStarted, onClose } = p
  const localHost = useBoard((s) => s.localHostId)
  const remote = !!hostId && hostId !== localHost
  const live = useBoard((s) => (remote ? null : s.restart))
  const [rebuild, setRebuild] = useState(!!status.source_dir)
  const [asking, run] = useAction()
  const [timedOut, setTimedOut] = useState(false)
  const [target] = useState(!release && update && status.deployed_commits?.length ? (status.deployed?.commit ?? null) : null)
  const [version] = useState(release === "update" ? stagedRelease(status) : release === "rollback" ? (status.release?.rollback_to ?? null) : null)
  const [boot] = useState(status.boot_id)
  const running = status.release?.running
  const logRef = useRef<HTMLPreElement>(null)
  const [asked, setAsked] = useState<{ readonly from: RestartState | null } | null>(null)
  const seeded = status.restart ? { phase: status.restart.phase, error: status.restart.error, log: status.restart.log.split("\n").filter(Boolean) } : null
  const current = remote ? null : asked && live === asked.from ? STARTING : (live ?? seeded)
  const [started, setStarted] = useState(false)
  const [watched, setWatched] = useState(!!current && current.phase !== "failed")
  if (current && current.phase !== "failed" && !watched) setWatched(true)
  const job = current && (current.phase !== "failed" || started || watched) ? current : null
  const inherited = job?.phase === "failed" && !started
  const inProgress = !!job && job.phase !== "failed"
  const logLines = job?.log.length ?? 0
  const restarting = job?.phase === "restarting"
  const { status: now, down } = useServerStatus(restarting ? localHost : null, "1 second")
  const back = !!now && now.boot_id !== boot
  const connected = useBoard((s) => s.connected)
  const serverStart = useServerStartProgress(restarting)
  useEffect(() => {
    if (back) window.location.reload()
  }, [back])
  useEffect(() => (restarting ? after("2 minutes", () => setTimedOut(true)) : undefined), [restarting])
  useLayoutEffect(() => {
    if (logRef.current && logLines > 0) logRef.current.scrollTop = logRef.current.scrollHeight
  }, [logLines])

  const call = (host: string) =>
    Effect.gen(function* () {
      if (release === "update") yield* mutate("admin.updateRelease", host, { version: version ?? "" })
      else if (release === "rollback") yield* mutate("admin.rollback", host, undefined)
      else if (target) return !(yield* mutate("admin.update", host, { commit: target })).up_to_date
      else yield* mutate("admin.restart", host, { rebuild })
      return true
    })

  const start = () => {
    if (asking.busy) return
    setTimedOut(false)
    if (remote && hostId) {
      void run(call(hostId)).then((exit) => Exit.isSuccess(exit) && (onStarted?.(), onClose()))
      return
    }
    if (!localHost) return
    setStarted(true)
    setAsked({ from: live })
    void run(call(localHost)).then((exit) => {
      if (Exit.isSuccess(exit)) {
        if (!exit.value) {
          setAsked(null)
          onClose()
        }
        return
      }
      setAsked(null)
      setStarted(false)
    })
  }

  const commits = (release ? [] : target ? status.deployed_commits : status.new_commits) ?? []
  const rollbackTo = version === "bundled" ? "the bundled version" : `v${version}`
  const action = release === "rollback" ? `Roll back to ${rollbackTo}` : release || target ? "Update & restart" : rebuild ? "Rebuild & restart" : "Restart"
  const title = release === "update" ? "Update Huntaway" : release === "rollback" ? "Roll back Huntaway" : target ? "Update server" : "Rebuild & restart server"
  return (
    <Modal title={title} onClose={inProgress && !timedOut ? () => {} : onClose} width="max-w-2xl">
      <div className="space-y-4 text-[13px]">
        {!job && release === "update" && version && status.release && <ReleaseUpdate release={status.release} version={version} remote={remote} />}
        {!job && release === "rollback" && (
          <>
            <p className="text-muted">
              Restarts the server on{" "}
              {version === "bundled" ? (
                "the version that came with the desktop app"
              ) : (
                <>
                  <span className="font-mono text-fg">v{version}</span>, the version before this one
                </>
              )}
              , and doesn&apos;t offer <span className="font-mono text-fg">v{running}</span> again.{" "}
              {remote ? "This page follows it until it's back." : "The board reloads once it's back."}
            </p>
            <Warning>
              v{running} may have migrated the database, and an older version might not work with it. Roll back only when v{running} doesn&apos;t work.
            </Warning>
          </>
        )}
        {!job && (
          <>
            {!release && (
              <p className="text-muted">
                {target ? (
                  <>
                    Fetches <span className="font-mono text-fg">{short(target)}</span>, which {status.update_from} runs, from origin and fast-forwards{" "}
                    <span className="font-mono text-fg">{status.source_dir}</span> to it. Then it rebuilds the UI and server and restarts in place. If either
                    build fails, the current server keeps running.
                  </>
                ) : rebuild ? (
                  <>
                    Rebuilds the UI and the shim from <span className="font-mono text-fg">{status.source_dir}</span> (installing its dependencies when its
                    lockfile changed), then restarts in place. If either build fails, the current server keeps running.
                  </>
                ) : (
                  "Restarts the server process without rebuilding."
                )}
              </p>
            )}
            {commits.length > 0 && (
              <div className="rounded-lg border border-line bg-panel/60 p-3">
                <div className="mb-1.5 text-[11px] font-semibold tracking-wide text-faint uppercase">
                  {target
                    ? `Deployed at ${status.update_from}, not on this server`
                    : `New on ${status.source_branch ?? "the checkout"} since this server started`}
                </div>
                <ul className="max-h-40 space-y-0.5 overflow-y-auto font-mono text-[12px] text-muted">
                  {commits.map((c) => (
                    <li key={c} className="flex gap-2">
                      <GitCommitHorizontal size={13} className="mt-0.5 shrink-0 text-faint" />
                      <span className="truncate">{c}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {status.running_agents > 0 && (
              <p className="text-[12.5px] text-muted">
                {status.running_agents} agent{status.running_agents === 1 ? " is" : "s are"} running. They keep going during the restart and the new server
                picks them back up.
              </p>
            )}
            {!release && status.dirty && (
              <Warning>
                {target
                  ? "The source checkout has uncommitted changes, so it can't be updated. Commit or discard them first."
                  : "The source checkout has uncommitted changes, and they'll be included in the build."}
              </Warning>
            )}
            {!release && status.source_branch && status.source_branch !== "master" && status.source_branch !== "main" && (
              <Warning>
                The source checkout is on <span className="font-mono">{status.source_branch}</span>, not master.
              </Warning>
            )}
            {status.source_dir && !target && !release && <Toggle checked={rebuild} onChange={setRebuild} label="Rebuild before restarting" />}
          </>
        )}
        {job && (
          <div className="space-y-3">
            {job.phase === "failed" ? (
              <div className="flex items-center gap-2 text-red-400">
                <CircleAlert size={15} /> {PHASES[job.phase] ?? job.phase}
              </div>
            ) : (
              <RestartProgress
                kind={release === "update" ? "release" : target ? "update" : !release && rebuild ? "rebuild" : "restart"}
                job={job}
                version={release === "update" ? version : null}
                server={serverStart}
                down={down || !connected}
                back={back}
              />
            )}
            {timedOut && !back && <Warning>{NOT_BACK}</Warning>}
            {job.error && <div className="rounded bg-red-500/10 p-2 font-mono text-[11.5px] whitespace-pre-wrap text-red-300">{job.error}</div>}
            {job.log.length > 0 && (
              <pre
                ref={logRef}
                className="max-h-72 overflow-auto rounded-md border border-line bg-[#0c0c10] p-2 font-mono text-[11.5px] leading-[1.45] whitespace-pre-wrap text-[#b9b9c8]"
              >
                {job.log.join("\n")}
              </pre>
            )}
            {job.phase === "failed" && <p className="text-[12px] text-muted">The server is still running {release ? `v${running}` : "the previous build"}.</p>}
          </div>
        )}
        <ModalFooter className="space-y-4">
          {asking.error && <div className="text-xs text-red-400">{asking.error}</div>}
          <div className="flex justify-end gap-2">
            {(!inProgress || timedOut) && (
              <Button variant="ghost" onClick={onClose}>
                Close
              </Button>
            )}
            {(!job || job.phase === "failed") && (
              <Button
                variant={release === "rollback" && !inherited ? "danger" : "primary"}
                disabled={asking.busy || (!!release && !version)}
                onClick={inherited ? () => setWatched(false) : start}
              >
                {asking.busy ? <Loader2 size={13} className="animate-spin" /> : release === "rollback" ? <Undo2 size={13} /> : <RotateCw size={13} />}{" "}
                {inherited ? `${action}…` : job ? "Try again" : action}
              </Button>
            )}
          </div>
        </ModalFooter>
      </div>
    </Modal>
  )
}

function ReleaseUpdate({ release, version, remote }: { release: ReleaseStatus; version: string; remote: boolean }) {
  const latest = release.latest?.version === version ? release.latest : null
  return (
    <>
      <div className="flex items-baseline gap-2 font-mono text-[15px]">
        <span className="text-muted">v{release.running}</span>
        <span className="text-faint">→</span>
        <span className="text-fg">v{version}</span>
        {latest?.prerelease && <span className="font-sans text-[11px] text-amber-300">prerelease</span>}
      </div>
      {latest && (
        <div className="rounded-lg border border-line bg-panel/60 p-3">
          <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] font-semibold tracking-wide text-faint uppercase">
            <span>Release notes</span>
            <a
              href={latest.url}
              target="_blank"
              rel="noreferrer"
              className="flex items-center gap-1 font-normal tracking-normal text-accent normal-case hover:underline"
            >
              On GitHub <ExternalLink size={11} />
            </a>
          </div>
          <div className="max-h-72 overflow-y-auto text-[12.5px]">
            {latest.notes?.trim() ? <Markdown text={latest.notes} /> : <span className="text-muted">This release has no notes.</span>}
          </div>
        </div>
      )}
      <p className="text-muted">
        Restarts the server on <span className="font-mono text-fg">v{version}</span>, which is downloaded and checked already, and{" "}
        {remote ? "this page follows it until it's back" : "the board reloads once it's back"}. If the restart fails, this server keeps running v
        {release.running}.
      </p>
      {release.shell?.outdated && (
        <p className="text-[12px] text-faint">
          The desktop app itself has an update too: {remote ? "this host's page" : "Settings → Server"} says how to install it.
        </p>
      )}
    </>
  )
}
