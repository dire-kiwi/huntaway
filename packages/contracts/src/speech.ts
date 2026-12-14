import { Schema } from "effect"
import { NullStr, StrArr } from "./schema.ts"

export const SPEECH_SAMPLE_RATE = 16_000
export const SPEECH_MAX_SECONDS = 300
export const SPEECH_MIN_SECONDS = 0.3

export const SpeechModel = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  description: Schema.String,
  size: Schema.Int,
  languages: StrArr,
  recommended: Schema.Boolean,
  installed: Schema.Boolean,
})
export interface SpeechModel extends Schema.Schema.Type<typeof SpeechModel> {}

export const SpeechDownload = Schema.Struct({
  model: Schema.String,
  phase: Schema.Literals(["downloading", "verifying"]),
  received: Schema.Int,
  total: Schema.Int,
})
export interface SpeechDownload extends Schema.Schema.Type<typeof SpeechDownload> {}

export const SpeechStatus = Schema.Struct({
  unsupported: NullStr,
  models: Schema.Array(SpeechModel),
  active: NullStr,
  downloading: Schema.NullOr(SpeechDownload),
  failed: Schema.NullOr(Schema.Struct({ model: Schema.String, reason: Schema.String })),
})
export interface SpeechStatus extends Schema.Schema.Type<typeof SpeechStatus> {}

export const SpeechTranscript = Schema.Struct({ text: Schema.String })
export interface SpeechTranscript extends Schema.Schema.Type<typeof SpeechTranscript> {}
