import { Schema } from "effect"

export const WorkerRequest = Schema.Union([
  Schema.Struct({ id: Schema.Int, kind: Schema.Literal("transcribe"), model: Schema.String, audio: Schema.String }),
  Schema.Struct({ id: Schema.Int, kind: Schema.Literal("sha256"), path: Schema.String }),
])
export type WorkerRequest = typeof WorkerRequest.Type

export const WorkerAnswer = Schema.Union([
  Schema.Struct({ id: Schema.Int, ok: Schema.Literal(true), text: Schema.String }),
  Schema.Struct({ id: Schema.Int, ok: Schema.Literal(false), error: Schema.String }),
])
export type WorkerAnswer = typeof WorkerAnswer.Type
