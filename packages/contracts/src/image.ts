import { Schema } from "effect"
import { AttachmentId, ProjectId, TaskId } from "./ids.ts"
import { Timestamp } from "./time.ts"

export const AspectRatio = Schema.Literals(["1:1", "16:9", "9:16", "4:3", "3:4"])
export type AspectRatio = typeof AspectRatio.Type

export const ImageGenerator = Schema.Literals(["antigravity", "gpt_image"])
export type ImageGenerator = typeof ImageGenerator.Type

export const ProjectImage = Schema.Struct({
  id: AttachmentId,
  project_id: ProjectId,
  task_id: Schema.NullOr(TaskId),
  attached: Schema.Boolean,
  title: Schema.String,
  prompt: Schema.String,
  aspect_ratio: Schema.NullOr(AspectRatio),
  name: Schema.String,
  size: Schema.Int,
  created_at: Timestamp,
})
export type ProjectImage = typeof ProjectImage.Type
