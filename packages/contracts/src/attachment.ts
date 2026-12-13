import { Schema } from "effect"
import { AttachmentId } from "./ids.ts"

export const Attachment = Schema.Struct({ id: AttachmentId, name: Schema.String, path: Schema.String, size: Schema.Int, mime: Schema.String })
export interface Attachment extends Schema.Schema.Type<typeof Attachment> {}

export const AttachmentData = Schema.Struct({ name: Schema.String, size: Schema.Int, mime: Schema.String, data: Schema.String })
export interface AttachmentData extends Schema.Schema.Type<typeof AttachmentData> {}
