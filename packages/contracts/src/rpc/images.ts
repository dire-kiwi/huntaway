import { Schema } from "effect"
import { Rpc, RpcGroup } from "effect/rpc"
import { NotFound } from "../errors.ts"
import { AttachmentId, ProjectId, TaskId } from "../ids.ts"
import { ProjectImage } from "../image.ts"
import { Auth, RequiredScope } from "../session.ts"

/**
 * HE-148: the images agents generated (docs/plan/07-agents.md, Generated images), a gallery to each project. Their files
 * are read with `attachments.get`. A change emits `images`.
 */
export class ImageRpcs extends RpcGroup.make(
  /** A project's gallery, the newest first. */
  Rpc.make("images.list", { payload: { project_id: ProjectId }, success: Schema.Array(ProjectImage) }).annotate(RequiredScope, "read"),
  /** The images attached to a task, the newest first. */
  Rpc.make("images.ofTask", { payload: { task_id: TaskId }, success: Schema.Array(ProjectImage) }).annotate(RequiredScope, "read"),
  /** Attaches an image to the task that generated it, or takes it off the task. It stays in the gallery. */
  Rpc.make("images.attach", { payload: { id: AttachmentId, attached: Schema.Boolean }, success: ProjectImage, error: NotFound }).annotate(
    RequiredScope,
    "operate",
  ),
  /** Takes an image out of the gallery and off its task. The thread that generated it still shows it. */
  Rpc.make("images.remove", { payload: { id: AttachmentId }, error: NotFound }).annotate(RequiredScope, "operate"),
).middleware(Auth) {}
