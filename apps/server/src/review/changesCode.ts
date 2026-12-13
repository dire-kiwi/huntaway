import { commandChangesCode } from "@huntaway/shared"
import { DONT_ASK_DENIAL } from "../permissions/prompts.ts"
import type { ToolUseRecord } from "../threads/ThreadReaders.ts"

const DENIALS = ["The command was declined.", "The user denied this action.", DONT_ASK_DENIAL]
const EDITS = new Set(["Edit", "MultiEdit", "Write", "NotebookEdit", "ApplyPatch"])

export const changesCode = (call: Pick<ToolUseRecord["call"], "name" | "input">, result: ToolUseRecord["result"]): boolean => {
  if (EDITS.has(call.name)) return result !== null && !result.is_error
  if (call.name !== "Bash") return false
  const input = call.input
  const command = typeof input === "object" && input !== null && "command" in input && typeof input.command === "string" ? input.command : ""
  return !(result !== null && result.is_error && DENIALS.some((d) => result.content.includes(d))) && commandChangesCode(command)
}
