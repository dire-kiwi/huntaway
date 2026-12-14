import { useAtomValue } from "@effect/atom-react"
import { boardAtom, query, type QueryResult } from "@huntaway/client"
import type { HostInfo } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Option } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { Download, Loader2, RotateCw } from "lucide-react"
import { useState } from "react"
import { useBoard } from "../../state/board"
import { loadedUiBuild, servedUiBuildAtom } from "../../state/uiBuild"
import { Button, resultError, resultValue, timeAgo } from "../ui"
import { PanelHeading } from "./parts"
import { Releases, ShellNotice } from "./server/RemoteServer"
import { PHASES, RestartModal, RunningServer, short, stagedRelease, useServerStatus } from "./server/RestartModal"

const noInfo: Atom.Atom<QueryResult<"host.info">> = Atom.make<QueryResult<"host.info">>(AsyncResult.initial())
const connectedAtom = Atom.make((get) => get(boardAtom).connected)
const watchedUiBuildAtom = servedUiBuildAtom.pipe(Atom.withRefresh("5 minutes"), Atom.refreshOnWindowFocus)
const newUiBuildAtom = Atom.make((get): boolean => {
  if (Option.getOrElse(get.self<boolean>(), () => false)) return true
  get.subscribe(connectedAtom, (connected) => connected && get.refresh(servedUiBuildAtom))
  const served = get(watchedUiBuildAtom)
  return AsyncResult.isSuccess(served) && served.value !== "" && served.value !== loadedUiBuild
})

export function useHostInfo(host: string | null): { info: HostInfo | null; error: string | null } {
  const result = useAtomValue(host ? query("host.info", host, undefined) : noInfo)
  return { info: resultValue(result) ?? null, error: resultError(result) }
}

const sidebarBtn = "mb-1 flex h-8 w-full items-center gap-2.5 rounded-md bg-accent/10 px-2.5 text-[12.5px] text-accent hover:bg-accent/15"

export function ReloadButton() {
  const fresh = useAtomValue(newUiBuildAtom)
  const live = useBoard((s) => s.restart)
  if (!fresh || live) return null
  return (
    <button onClick={() => window.location.reload()} title="The server has a newer version of the board than this page is running" className={sidebarBtn}>
      <RotateCw size={14} />
      <span className="truncate">New version · Reload</span>
    </button>
  )
}

export function UpdateButton() {
  const host = useBoard((s) => s.localHostId)
  const { status } = useServerStatus(host, "30 seconds", { focus: true })
  const live = useBoard((s) => s.restart)
  const [open, setOpen] = useState(false)
  const busy = live && live.phase !== "failed"
  const deployed = status?.deployed_commits?.length ?? 0
  const pending = deployed || (status?.new_commits?.length ?? 0)
  const release = stagedRelease(status)
  if (!busy && pending === 0 && !release && !open) return null
  return (
    <>
      <button onClick={() => setOpen(true)} className={sidebarBtn}>
        {busy ? <Loader2 size={14} className="animate-spin" /> : <RotateCw size={14} />}
        <span className="truncate">
          {busy
            ? (PHASES[live.phase] ?? live.phase)
            : release
              ? `v${release} · Update`
              : `${pending} new commit${pending === 1 ? "" : "s"} · ${deployed ? "Update" : "Restart"}`}
        </span>
      </button>
      {open && status && <RestartModal status={status} update={deployed > 0} release={release ? "update" : undefined} onClose={() => setOpen(false)} />}
    </>
  )
}

export function ServerPanel({ small }: { small?: boolean | undefined }) {
  const host = useBoard((s) => s.localHostId)
  const { info } = useHostInfo(host)
  const { status } = useServerStatus(host, "15 seconds", { focus: true })
  const [open, setOpen] = useState<"restart" | "update" | "release" | "rollback" | null>(null)
  const deployed = status?.deployed
  const ahead = status?.deployed_commits?.length ?? 0
  const release = status?.release
  const staged = stagedRelease(status)
  return (
    <section>
      <PanelHeading
        title="Server"
        small={small}
        description={small ? undefined : "What this board's own server runs, and its restarts and updates."}
        help={small ? undefined : "Agents keep running through a restart. A linked host's server is on its page, from Settings → Hosts."}
      >
        {staged && (
          <Button size="sm" variant="primary" onClick={() => setOpen("release")}>
            <Download size={13} /> Update to v{staged}
          </Button>
        )}
        {ahead > 0 && (
          <Button size="sm" variant="primary" onClick={() => setOpen("update")}>
            <Download size={13} /> Update to {short(deployed?.commit)}
          </Button>
        )}
        <Button size="sm" onClick={() => setOpen("restart")} disabled={!status}>
          <RotateCw size={13} /> {status?.source_dir || !release ? "Rebuild & restart" : "Restart"}
        </Button>
      </PanelHeading>
      <div className={clsx("space-y-1.5 rounded-xl border border-line p-4 text-[12.5px] text-muted", small ? "mt-3" : "mt-5")}>
        {status ? (
          <>
            <RunningServer status={status} info={info} />
            {status.source_dir ? (
              <div>
                Source <span className="font-mono">{status.source_dir}</span> is at <span className="font-mono text-fg">{short(status.source_commit)}</span>
                {status.source_branch && (
                  <>
                    {" "}
                    on <span className="font-mono">{status.source_branch}</span>
                  </>
                )}
                {status.new_commits?.length ? (
                  <span className="text-accent">, {status.new_commits.length} commit(s) ahead of the running server</span>
                ) : (
                  <span>, the same as the running server</span>
                )}
              </div>
            ) : (
              !release && <div>No source checkout found, so restart reuses the current binary. Start the server with --source-dir to enable rebuilds.</div>
            )}
            {status.update_from && (
              <div>
                Follows <span className="font-mono">{status.update_from}</span>
                {deployed?.commit && (
                  <>
                    , which runs <span className="font-mono text-fg">{short(deployed.commit)}</span>
                    {ahead > 0 ? (
                      <span className="text-accent">, {ahead} commit(s) ahead of this server</span>
                    ) : deployed.commit === status.running_commit ? (
                      <span>, the same as this server</span>
                    ) : null}
                  </>
                )}
                {deployed ? ` (checked ${timeAgo(deployed.checked_at)})` : ", not checked yet"}
                {deployed?.error && <div className="mt-1 font-mono text-[11.5px] text-red-300">{deployed.error}</div>}
              </div>
            )}
          </>
        ) : (
          <div>Loading…</div>
        )}
      </div>
      {status && release && host && <Releases hostId={host} release={release} onRollback={() => setOpen("rollback")} />}
      {release?.shell?.outdated && <ShellNotice release={release} />}
      {open && status && (
        <RestartModal
          status={status}
          update={open === "update"}
          release={open === "release" ? "update" : open === "rollback" ? "rollback" : undefined}
          onClose={() => setOpen(null)}
        />
      )}
    </section>
  )
}
