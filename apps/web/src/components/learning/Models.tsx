// HE-134: a subject's two models (docs/plan/16-learning.md, "Two models"): its thread's own, which talks with the user
// (the task's, as any thread's), and the one its guide and questions are built on, by the thread's `learning-builder`
// subagent. Only Claude Code is given the subagent, so only a subject whose thread runs on it is offered the second.
import { agentOf, type HostAgentConfig as ClaudeConfig } from "@huntaway/client"
import { modelOptions } from "../../agents"
import { ModelPicker } from "../layout/newTask/ModelPicker"

/** Whether a thread on `config` can build on another model: Claude Code takes the builder, Codex and ACP agents don't. */
export const hasBuilder = (config: ClaudeConfig | undefined): boolean => agentOf(config) === "claude"

export const THREAD_MODEL_HELP =
  "The model you talk with in the subject's thread: it asks the questions, marks your answers and says what was right. A fast one keeps a sitting moving. Change it later beside the thread's message box."

export const BUILD_MODEL_HELP =
  "The model that reads the code, writes the guide and prepares each question with its answer. The thread hands it that work as a subagent (learning-builder) and waits for it. “Same as the thread” has the thread do it all itself. Claude Code threads only."

/** The model a subject's guide and questions are built on: one of Claude's, or the thread's own. */
export function BuildModelPicker({
  value,
  onChange,
  commitOnBlur,
  className,
}: {
  value: string
  onChange: (model: string) => void
  commitOnBlur?: boolean | undefined
  className?: string | undefined
}) {
  return (
    <ModelPicker
      title="Model for the guide and questions"
      defaultLabel="Same as the thread"
      value={value}
      onChange={onChange}
      options={modelOptions(undefined, null)}
      commitOnBlur={commitOnBlur}
      className={className}
    />
  )
}
