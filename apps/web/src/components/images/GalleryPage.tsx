// HE-148: a project's generated images (`/p/<project>/images`; docs/plan/09-frontend.md, Generated images): what its
// tasks' agents made with the `images` MCP server, the newest first. Each says its task, can be attached to it or taken
// off, and removed.
import { useAtomValue } from "@effect/atom-react"
import { query, type HostProject as Project } from "@huntaway/client"
import type { ProjectImage } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Images, Paperclip, Trash2 } from "lucide-react"
import { useState } from "react"
import { useBoard } from "../../state/board"
import { useMutation } from "../../state/mutation"
import { navigate, openTaskModal } from "../../state/route"
import { useProject } from "../boardHelpers"
import { Ago, Button, ConfirmModal, Help, IconButton, Loading, MenuButton } from "../ui"
import { GeneratedImage } from "./GeneratedImage"

/** How many are shown at first, and more at a time: each is a file read from the host. */
const PAGE = 24

export function GalleryPage({ projectId }: { projectId: string }) {
  const project = useProject(projectId)
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        <button className="no-drag min-w-0 truncate text-[12.5px] text-muted hover:text-fg" onClick={() => navigate({ name: "board", projectId })}>
          {project?.name ?? "Project"}
        </button>
        <span className="text-faint">/</span>
        <h1 className="flex items-center gap-1.5 text-[14px] font-semibold">
          <Images size={15} className="text-accent" /> Images
        </h1>
        <Help label="Images" className="no-drag">
          Images this project&apos;s tasks generated. Any task&apos;s agent (Claude Code, Codex or an ACP agent) can make them, with the Antigravity or Codex
          (GPT Image) account on the project&apos;s host: ask for one in the task. An image is attached to the task that made it, which shows it too; the
          paperclip takes it off or puts it back.
        </Help>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-6xl p-6 narrow:p-3">{project ? <Gallery project={project} /> : <div className="text-muted">Project not found.</div>}</div>
      </div>
    </div>
  )
}

function Gallery({ project }: { project: Project }) {
  const result = useAtomValue(query("images.list", project.host_id, { project_id: project.id }))
  const [shown, setShown] = useState(PAGE)
  const [removing, setRemoving] = useState<ProjectImage | null>(null)
  const [, remove] = useMutation("images.remove")
  return (
    <Loading result={result}>
      {(images) =>
        images.length === 0 ? (
          <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">
            No images yet. Ask a task&apos;s agent to generate one, and it shows up here.
          </div>
        ) : (
          <>
            <ul className="grid grid-cols-[repeat(auto-fill,minmax(210px,1fr))] gap-4 narrow:grid-cols-2 narrow:gap-3" aria-label="Images">
              {images.slice(0, shown).map((image) => (
                <Card key={image.id} image={image} host={project.host_id} onRemove={() => setRemoving(image)} />
              ))}
            </ul>
            {images.length > shown && (
              <div className="mt-5 text-center">
                <Button size="sm" onClick={() => setShown(shown + PAGE)}>
                  Show more ({images.length - shown})
                </Button>
              </div>
            )}
            {removing && (
              <ConfirmModal
                title={`Remove “${removing.title}”?`}
                body="It goes from the gallery and from its task. The thread that generated it still shows it."
                action="Remove"
                danger
                onConfirm={() => remove(project.host_id, { id: removing.id })}
                onClose={() => setRemoving(null)}
              />
            )}
          </>
        )
      }
    </Loading>
  )
}

function Card({ image, host, onRemove }: { image: ProjectImage; host: string; onRemove: () => void }) {
  const task = useBoard((s) => (image.task_id === null ? undefined : s.tasks[image.task_id]))
  const [{ busy, error }, attach] = useMutation("images.attach")
  const says = image.attached ? `Take it off ${task?.key ?? "its task"}` : `Attach it to ${task?.key ?? "its task"}`
  return (
    <li className="min-w-0">
      <GeneratedImage hostId={host} file={image} title={image.title} prompt={image.prompt} className="aspect-square w-full" />
      <div className="mt-1.5 flex items-start gap-1">
        <div className="min-w-0 flex-1">
          <div className="truncate text-[13px]" title={image.prompt}>
            {image.title}
          </div>
          <div className="flex items-center gap-1.5 text-[11.5px] text-faint">
            {task ? (
              <button className="font-mono hover:text-fg hover:underline" title={task.title} onClick={() => openTaskModal(task.id)}>
                {task.key}
              </button>
            ) : (
              <span>{image.task_id === null ? "Deleted task" : "Task"}</span>
            )}
            · <Ago at={image.created_at} />
          </div>
        </div>
        {image.task_id !== null && (
          <IconButton
            title={says}
            aria-label={says}
            aria-pressed={image.attached}
            disabled={busy}
            onClick={() => void attach(host, { id: image.id, attached: !image.attached })}
          >
            <Paperclip size={13} className={clsx(image.attached && "text-accent")} />
          </IconButton>
        )}
        <IconButton title="Remove" aria-label={`Remove ${image.title}`} onClick={onRemove}>
          <Trash2 size={13} />
        </IconButton>
      </div>
      {error && <div className="text-[11.5px] text-red-300">{error}</div>}
    </li>
  )
}
