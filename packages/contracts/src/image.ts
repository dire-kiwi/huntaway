import { Schema } from "effect"
import { AttachmentId, ProjectId, TaskId } from "./ids.ts"
import { Timestamp } from "./time.ts"

/** The shapes an image can be asked for in, width to height. */
export const AspectRatio = Schema.Literals(["1:1", "16:9", "9:16", "4:3", "3:4"])
export type AspectRatio = typeof AspectRatio.Type

/** HE-167: which backend generates and edits images (`images` MCP server): Antigravity (`agy`) or GPT Image (Codex). */
export const ImageGenerator = Schema.Literals(["antigravity", "gpt_image"])
export type ImageGenerator = typeof ImageGenerator.Type

/**
 * HE-148: an image an agent generated, in its project's gallery. Its file is an attachment (`attachments.get` with `id`
 * and `name`), so the image has its attachment's id.
 */
export const ProjectImage = Schema.Struct({
  id: AttachmentId,
  project_id: ProjectId,
  /** The task whose agent generated it; null once that task is deleted. */
  task_id: Schema.NullOr(TaskId),
  /** It's shown with that task, besides in the gallery. */
  attached: Schema.Boolean,
  title: Schema.String,
  prompt: Schema.String,
  /** Null when none was asked for. */
  aspect_ratio: Schema.NullOr(AspectRatio),
  /** Its file's name. */
  name: Schema.String,
  size: Schema.Int,
  created_at: Timestamp,
})
export type ProjectImage = typeof ProjectImage.Type
