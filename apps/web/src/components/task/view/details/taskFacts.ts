import { documentsOnly, isAssistant, isLearningThread, isPenThread, isPensThread, isScratch, isStackThread, type HostTask as Task } from "@huntaway/client"
import { isGroupTask } from "../../../boardHelpers"

export function taskFacts(task: Task) {
  const groupTask = isGroupTask(task)
  const docsOnly = documentsOnly(task)
  const scratch = isScratch(task)
  const pensThread = isPensThread(task)
  const penThread = isPenThread(task)
  const assistant = isAssistant(task)
  const stackThread = isStackThread(task)
  const learningThread = isLearningThread(task)
  const lasting = assistant || pensThread || penThread || stackThread || learningThread
  const code = !groupTask && !docsOnly && !scratch && !lasting
  const mergeable = task.kind === "task" && !!task.project_id && code && !task.parent_id
  const showMergesInto = mergeable && (task.use_worktree || !!task.branch || !!task.merges_into) && (task.status !== "done" || !!task.merges_into)
  return { groupTask, docsOnly, scratch, pensThread, penThread, stackThread, learningThread, assistant, lasting, code, showMergesInto }
}
