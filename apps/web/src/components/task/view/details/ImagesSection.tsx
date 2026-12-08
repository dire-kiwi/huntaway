import { useAtomValue } from "@effect/atom-react"
import { hostHas, query, type HostTask as Task } from "@huntaway/client"
import { Capability, TaskId, type ProjectId } from "@huntaway/contracts"
import { useBoard } from "../../../../state/board"
import { navigate } from "../../../../state/route"
import { GeneratedImage } from "../../../images/GeneratedImage"
import { resultValue } from "../../../ui"
import { Section } from "./Section"

/** HE-148: the generated images attached to a task; nothing without any. */
export function ImagesSection({ task }: { task: Task }) {
  const has = useBoard((s) =>
    hostHas(
      s.hosts.find((h) => h.id === task.host_id),
      Capability.images,
    ),
  )
  return has && task.kind === "task" && task.project_id !== null ? <Attached task={task} projectId={task.project_id} /> : null
}

function Attached({ task, projectId }: { task: Task; projectId: ProjectId }) {
  const images = resultValue(useAtomValue(query("images.ofTask", task.host_id, { task_id: TaskId.make(task.id) })))
  if (!images?.length) return null
  return (
    <Section
      title="Images"
      right={
        <button className="text-[11.5px] text-faint hover:text-fg" onClick={() => navigate({ name: "images", projectId })}>
          Gallery
        </button>
      }
    >
      <div className="grid grid-cols-3 gap-2" data-task-images>
        {images.map((i) => (
          <GeneratedImage key={i.id} hostId={task.host_id} file={i} title={i.title} prompt={i.prompt} className="aspect-square w-full" />
        ))}
      </div>
    </Section>
  )
}
