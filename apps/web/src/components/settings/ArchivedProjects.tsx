import { mutate, type HostProject as Project } from "@huntaway/client"
import { Exit } from "effect"
import { Archive, ArchiveRestore } from "lucide-react"
import { useMemo, useState } from "react"
import { parse } from "../../router"
import { board, useBoard } from "../../state/board"
import { exitError, runExit, useMutation } from "../../state/mutation"
import { navigate } from "../../state/route"
import { profileNames } from "../boardHelpers"
import { Button, Modal, timeAgo } from "../ui"
import { PanelHeading, SaveFooter } from "./parts"

export function ArchiveProjectModal({ project, onClose }: { project: Project; onClose: () => void }) {
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const archive = (): void => {
    setErr(null)
    setBusy(true)
    void runExit(mutate("projects.update", project.host_id, { id: project.id, patch: { archived: true } })).then((exit) => {
      if (!Exit.isSuccess(exit)) {
        setErr(exitError(exit))
        setBusy(false)
        return
      }
      const route = parse(window.location.pathname)
      const taskId = route.name === "task" ? route.taskId : new URLSearchParams(window.location.search).get("task")
      const here = ("projectId" in route && route.projectId === project.id) || (!!taskId && board.get().tasks[taskId]?.project_id === project.id)
      onClose()
      if (here) navigate({ name: "home" }, true)
    })
  }
  return (
    <Modal title={`Archive ${project.name}`} onClose={onClose}>
      <p className="mb-4 text-[13px] text-muted">
        The project goes off the board: out of the sidebar, the inbox and its group, and agents can&apos;t add tasks to it. Its tasks, worktrees and branches
        are kept. To bring it back, unarchive it in Settings → Archived projects.
      </p>
      <SaveFooter
        error={err}
        onCancel={onClose}
        busy={busy}
        onSubmit={archive}
        submitLabel={
          <>
            <Archive size={13} /> Archive project
          </>
        }
      />
    </Modal>
  )
}

const key = (p: Project): string => `${p.host_id}:${p.id}`

export function ArchivedProjectsPanel() {
  const hosts = useBoard((s) => s.hosts)
  const profiles = useBoard((s) => s.profiles)
  const archived = useBoard((s) => s.archived)
  const list = useMemo(() => archived.toSorted((a, b) => (b.archived_at ?? "").localeCompare(a.archived_at ?? "")), [archived])
  const [state, update] = useMutation("projects.update")
  const [last, setLast] = useState<Project | null>(null)
  if (!profiles.length) return null
  const manyProfiles = profileNames(profiles).length > 1
  const manyHosts = new Set(profiles.map((p) => p.host_id)).size > 1
  const err = state.error !== null && last ? `Unarchiving ${last.name}: ${state.error}` : null
  return (
    <section>
      <PanelHeading title="Archived projects" description="Projects taken off the board. Their tasks, worktrees and branches are kept." />
      <div className="mt-5 rounded-xl border border-line">
        {!list.length ? (
          <div className="px-4 py-3 text-[12.5px] text-faint">
            No archived projects. Archive one from its menu in the sidebar (right-click it) or its settings.
          </div>
        ) : (
          list.map((p) => (
            <div key={key(p)} className="flex items-center gap-3 border-b border-line px-4 py-2.5 last:border-b-0">
              <div className="min-w-0 flex-1">
                <div className="truncate text-[13px]">
                  {p.name} <span className="text-faint">{p.key}</span>
                </div>
                <div className="truncate text-[11.5px] text-faint">
                  {[
                    manyProfiles && profiles.find((x) => x.host_id === p.host_id && x.id === p.profile_id)?.name,
                    manyHosts && hosts.find((h) => h.id === p.host_id)?.name,
                    p.archived_at && `archived ${timeAgo(p.archived_at)}`,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </div>
              </div>
              <Button
                size="sm"
                disabled={state.busy && last !== null && key(last) === key(p)}
                onClick={() => {
                  setLast(p)
                  void update(p.host_id, { id: p.id, patch: { archived: false } })
                }}
              >
                <ArchiveRestore size={13} /> Unarchive
              </Button>
            </div>
          ))
        )}
      </div>
      {err && <div className="mt-2 text-xs text-red-400">{err}</div>}
    </section>
  )
}
