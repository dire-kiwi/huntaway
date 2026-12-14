import { Effect } from "effect"
import { RunId } from "@huntaway/contracts"
import type { Project, Task } from "@huntaway/contracts"
import { projectStart } from "../../agents/prompts/project.ts"
import type { FinishDue, WorkflowFactsReader, WorkflowTask } from "../../agents/WorkflowFacts.ts"
import { workflowMergeFinish } from "../../prompts/workflowDone.ts"
import { asksFinish, columnText, doneNote, flowEdges, inputValue, mergeFinishThen, opensPr, takesStartPrompt, waitingColumn } from "../graph.ts"
import { columnsOf, projectOf, valueSource, withFinish, workColumn } from "./core.ts"
import type { Deps } from "./core.ts"
import { mergesToDone } from "./start.ts"

export const factsReader = (d: Deps): WorkflowFactsReader => ({
  startInstructions: (task: WorkflowTask, project: Pick<Project, "start_prompt"> | null) =>
    Effect.gen(function* () {
      if (project === null || !takesStartPrompt(task)) return null
      const found = yield* workColumn(d, task, "in_progress")
      const full = found === null ? null : yield* d.taskRepo.get(task.id)
      return found === null || full === null
        ? null
        : columnText(yield* valueSource(d, found[0], full, yield* projectOf(d, full.project_id), null), found[1], projectStart(project))
    }),
  boardOpensPr: (task: WorkflowTask) =>
    Effect.gen(function* () {
      if (task.merging === true || task.remerge === true) return false
      const found = yield* workColumn(d, task, "in_progress")
      return found !== null && opensPr(found[0].graph, found[1].id)
    }),
  mergeInstructions: (task: Task) =>
    Effect.gen(function* () {
      const found = yield* workColumn(d, task, "ready_for_merge")
      if (found === null) return null
      const [w, n] = found
      return inputValue(yield* valueSource(d, w, task, yield* projectOf(d, task.project_id), null), n, "prompt", n.prompt).trim() || null
    }),
  mergeFinish: (task: Task) =>
    Effect.gen(function* () {
      const found = yield* mergesToDone(d, task)
      const then = found === null ? null : mergeFinishThen(found[0].graph, found[1])
      return then === null ? null : workflowMergeFinish(then)
    }),
  finishDue: (task: Task) =>
    Effect.gen(function* () {
      if (task.kind !== "task" || task.project_id === null) return null
      const p = yield* projectOf(d, task.project_id)
      if (p === null || p.archived_at !== null) return null
      const takes = takesStartPrompt(task)
      for (const r of yield* d.store.running(task.id)) {
        const n = waitingColumn(r)
        if (n === null || !(yield* d.reviewRepo.laterRun(task.id, r.task_run === null ? null : RunId.make(r.task_run)))) continue
        return {
          workflow_id: r.workflow_id,
          node: n.id,
          status: n.status,
          run_id: r.id,
          asksFinish: asksFinish(n, takes),
          note: doneNote(r.graph, n),
        } satisfies FinishDue
      }
      const found = (yield* columnsOf(d, task.project_id, "in_progress")).find(
        ([w, n]) => n.done_when === "finish" || flowEdges(w.graph).some((e) => e.from === n.id),
      )
      if (found === undefined) return null
      const [w, n] = found
      return { workflow_id: w.id, node: n.id, status: n.status, run_id: null, asksFinish: asksFinish(n, takes), note: doneNote(w.graph, n) } satisfies FinishDue
    }),
  withFinish: (task: Task, text: string) => withFinish(d, task, text),
})
