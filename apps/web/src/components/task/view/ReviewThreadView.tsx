// A review thread's own view (plan task 4.6; the old view/ReviewThreadView.tsx): a reviewer's, summarizer's or workflow
// step's conversation, beside the review or summary it's working on.
import { isSummaryThread, isWorkflowThread, type HostTask as Task } from "@huntaway/client"
import { clsx } from "clsx"
import { ChevronLeft, ChevronRight, GitBranch, Square, X } from "lucide-react"
import { useState } from "react"
import { useBoard } from "../../../state/board"
import { navigate, openTask } from "../../../state/route"
import { exitError, useMutation } from "../../../state/mutation"
import { useProject } from "../../boardHelpers"
import { AgentsPill } from "../../layout/AgentsPill"
import { ContextPill } from "../Context"
import { ChangeSummaryView, reviewParts, ReviewSummary } from "../Review"
import { Thread } from "../Thread"
import { Button, cost, IconButton } from "../../ui"
import { PanelButtons, useControlsFit, useWide, type Mode } from "./layout"
import { Row, Section } from "./details/Section"
import { SubagentsSection } from "./details/SubagentsSection"
import { useHydratedTask } from "./useSoughtTask"
import { WindowControlsSpace } from "../../layout/WindowControls"

const NO_REVIEW = <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">No review has run yet.</div>
const NO_STEP = <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">This step hasn't run yet.</div>
const NO_SUMMARY = <div className="rounded-xl border border-dashed border-line p-6 text-center text-[13px] text-muted">No summary has been written yet.</div>

/** A review thread: the reviewer's conversation, beside the review it's working on. */
export function ReviewThreadView({ thread, mode }: { thread: Task; mode: Mode }) {
  const boardParent = useBoard((s) => (thread.parent_id ? s.tasks[thread.parent_id] : undefined))
  const parent = useHydratedTask(boardParent)
  const project = useProject(thread.project_id)
  const [rootRef, wide, width] = useWide()
  // The pills and Stop beside the title while they fit (in the side panel they often don't); else in a row of their own.
  const [titleRowRef, controlsInRow] = useControlsFit(true, width, thread.id)
  const key = parent && `${project?.key ?? "T"}-${parent.number}`
  // Which of the task's reviewers this is, when it has several. A summary thread summarises its changes instead.
  const reviewer = parent?.review ? reviewParts(parent.review).find((p) => p.thread_id === thread.id)?.label : undefined
  const summary = isSummaryThread(thread)
  // A workflow's step: its title names the step and the workflow.
  const step = isWorkflowThread(thread)
  const back = () => (parent ? openTask(parent.id) : project ? navigate({ name: "board", projectId: project.id }) : history.back())
  const [stopErr, setStopErr] = useState<{ thread: string; text: string } | null>(null)
  const [, stopRun] = useMutation("tasks.stop")
  const stop = () => {
    setStopErr(null)
    void stopRun(thread.host_id, { id: thread.id }).then((exit) => {
      const why = exitError(exit)
      if (why !== null) setStopErr({ thread: thread.id, text: `Couldn't stop the reviewer: ${why}` })
    })
  }
  const err = stopErr?.thread === thread.id ? stopErr.text : null
  const side = !!parent && wide
  const controls = (
    <>
      {/* HE-112: the subagents are in the column beside the thread where it's shown. */}
      {!side && <AgentsPill task={thread} />}
      <ContextPill task={thread} />
      {thread.running && (
        <Button size="sm" onClick={stop}>
          <Square size={11} fill="currentColor" /> Stop
        </Button>
      )}
    </>
  )
  return (
    <div ref={rootRef} className="flex h-full min-h-0 flex-col">
      <header className={clsx("shrink-0 border-b border-line", mode === "page" && "drag")}>
        <div ref={titleRowRef} className="flex h-12 items-center gap-2 px-3">
          <IconButton className="no-drag narrow:-ml-1.5" title="Back" onClick={back}>
            <ChevronLeft size={16} />
          </IconButton>
          <button
            className="no-drag shrink-0 text-[12.5px] text-muted hover:text-fg narrow:hidden"
            onClick={() => project && navigate({ name: "board", projectId: project.id })}
          >
            {project?.name}
          </button>
          <ChevronRight size={12} className="shrink-0 text-faint narrow:hidden" />
          {parent && (
            <>
              <button className="no-drag shrink-0 font-mono text-[12px] text-faint hover:text-fg" onClick={back}>
                {key}
              </button>
              <ChevronRight size={12} className="shrink-0 text-faint" />
            </>
          )}
          <h1 className="min-w-0 truncate text-[13.5px] font-medium">
            {step ? (
              thread.title
            ) : summary ? (
              "Summary"
            ) : (
              <>
                Review
                {reviewer && parent?.review && parent.review.reviewers.length > 1 && <span className="font-normal text-muted"> · {reviewer}</span>}
              </>
            )}
          </h1>
          <div className="no-drag ml-auto flex shrink-0 items-center gap-2">
            {controlsInRow && controls}
            {mode !== "page" && <PanelButtons mode={mode} />}
          </div>
          {mode === "page" && <WindowControlsSpace side="right" className="-mr-3" />}
        </div>
        {!controlsInRow && <div className="no-drag flex flex-wrap items-center gap-2 px-3 pb-2">{controls}</div>}
      </header>
      {err && (
        <div className="flex shrink-0 items-start gap-1 border-b border-line px-3 py-2 text-[11.5px] text-red-400">
          <span className="min-w-0 flex-1">{err}</span>
          <IconButton className="h-5 w-5" title="Dismiss" onClick={() => setStopErr(null)}>
            <X size={12} />
          </IconButton>
        </div>
      )}
      <div className="flex min-h-0 flex-1">
        <main className="min-w-0 flex-1">
          <Thread
            key={`${thread.host_id}:${thread.id}`}
            task={thread}
            cwd={parent?.worktree_path ?? project?.repo_path}
            placeholder={step ? "Ask about its findings…" : summary ? "Ask about the changes…" : "Ask the reviewer about its findings…"}
            empty={step ? NO_STEP : summary ? NO_SUMMARY : NO_REVIEW}
          />
        </main>
        {parent && side && (
          <aside className="w-[320px] shrink-0 overflow-y-auto border-l border-line bg-panel/40">
            <Section title={step ? "Working on" : summary ? "Summarising" : "Reviewing"}>
              <button className="text-left text-[13px] text-fg hover:underline" onClick={back}>
                <span className="mr-1.5 font-mono text-[12px] text-faint">{key}</span>
                {parent.title}
              </button>
              {parent.branch && (
                <div className="mt-1.5 flex items-center gap-1 font-mono text-[11.5px] text-muted">
                  <GitBranch size={11} className="shrink-0" />
                  <span className="truncate">{parent.branch}</span>
                </div>
              )}
            </Section>
            {step ? null : summary ? (
              <Section title="Latest summary">
                <ChangeSummaryView task={parent} threadId={thread.id} />
              </Section>
            ) : (
              <Section title="Latest review">
                <ReviewSummary task={parent} threadId={thread.id} />
              </Section>
            )}
            <SubagentsSection task={thread} />
            <Section title={step ? "Agent" : summary ? "Summarizer" : "Reviewer"}>
              <Row label="Cost">{cost(thread.cost_usd) ?? "—"}</Row>
              <Row label="Session">{thread.session_id ? <span className="font-mono text-[11px]">{thread.session_id}</span> : "—"}</Row>
            </Section>
          </aside>
        )}
      </div>
    </div>
  )
}
