import { useBoard } from "../../state/board"
import { MenuButton } from "../ui"
import { WindowControlsSpace } from "../layout/WindowControls"
import { useProjectAssistant } from "./assistant"
import { TaskView } from "./TaskView"

/**
 * HE-163: `/p/<project>/assistant`, the project's own assistant, full width as the profile's is (`AssistantPage`), made by
 * the project's host the first time it's opened.
 */
export function ProjectAssistantPage({ projectId }: { projectId: string }) {
  const project = useBoard((s) => s.projects.find((p) => p.id === projectId))
  const loaded = useBoard((s) => s.loaded)
  const { taskId, error, unsupported } = useProjectAssistant(project)
  if (taskId) return <TaskView key={taskId} taskId={taskId} />
  const name = project?.name ?? "The project"
  return (
    <div className="flex h-full flex-col">
      <div className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-3">
        <MenuButton />
        <WindowControlsSpace side="right" className="-mr-3 ml-auto" />
      </div>
      <div className="p-8 text-muted">
        {!project
          ? loaded
            ? "Project not found."
            : "Opening the assistant…"
          : error
            ? `Couldn't open ${name}'s assistant: ${error}`
            : unsupported
              ? `${name}'s host runs an older Huntaway, which has no project assistants. It has once it's updated.`
              : "Opening the assistant…"}
      </div>
    </div>
  )
}
