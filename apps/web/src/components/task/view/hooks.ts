import type { HostTask as Task } from "@huntaway/client"
import { useBoard } from "../../../state/board"
import { taskConfig, useAvailableConfigs, useProject } from "../../boardHelpers"

export function useThreadConfig(task: Task) {
  const project = useProject(task.project_id)
  return { current: useBoard((s) => taskConfig(s, task)), available: useAvailableConfigs(task.host_id, task.profile_id, project) }
}
