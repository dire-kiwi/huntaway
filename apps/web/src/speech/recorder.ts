import { SPEECH_SAMPLE_RATE } from "@huntaway/contracts"
import { Effect, Schema } from "effect"

export class RecordFailed extends Schema.TaggedError<RecordFailed, { readonly brand: unique symbol }>()("RecordFailed", { message: Schema.String }) {}

export interface Recording {
  readonly level: () => number
  readonly finish: Effect.Effect<Uint8Array, RecordFailed>
  readonly cancel: Effect.Effect<void>
}

export const cannotRecord = (): string | null =>
  typeof MediaRecorder === "undefined" || !globalThis.navigator?.mediaDevices?.getUserMedia
    ? !globalThis.isSecureContext
      ? "The browser only lets a page use the microphone over https or on localhost"
      : "This browser can't record from a microphone"
    : null

export const floatToPcm16 = (samples: Float32Array): Uint8Array => {
  const out = new Uint8Array(samples.length * 2)
  const view = new DataView(out.buffer)
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i] ?? 0))
    view.setInt16(i * 2, Math.round(s < 0 ? s * 32768 : s * 32767), true)
  }
  return out
}

const failed = (what: string) => (e: unknown) => new RecordFailed({ message: `${what}: ${e instanceof Error ? e.message : String(e)}` })

const micRefused = (e: unknown) =>
  new RecordFailed({
    message:
      e instanceof DOMException && e.name === "NotAllowedError"
        ? "The browser wasn't allowed to use the microphone"
        : e instanceof DOMException && e.name === "NotFoundError"
          ? "There's no microphone"
          : `The microphone couldn't be used: ${e instanceof Error ? e.message : String(e)}`,
  })

const toPcm = (blob: Blob, context: AudioContext) =>
  Effect.gen(function* () {
    const bytes = yield* Effect.tryPromise({ try: () => blob.arrayBuffer(), catch: failed("Reading the recording") })
    const decoded = yield* Effect.tryPromise({ try: () => context.decodeAudioData(bytes), catch: failed("Decoding the recording") })
    const offline = new OfflineAudioContext(1, Math.max(1, Math.ceil(decoded.duration * SPEECH_SAMPLE_RATE)), SPEECH_SAMPLE_RATE)
    const source = offline.createBufferSource()
    source.buffer = decoded
    source.connect(offline.destination)
    source.start()
    return floatToPcm16((yield* Effect.tryPromise({ try: () => offline.startRendering(), catch: failed("Resampling the recording") })).getChannelData(0))
  })

export const startRecording: Effect.Effect<Recording, RecordFailed> = Effect.gen(function* () {
  const why = cannotRecord()
  if (why !== null) return yield* new RecordFailed({ message: why })
  const stream = yield* Effect.tryPromise({
    try: () => navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } }),
    catch: micRefused,
  })
  const context = new AudioContext()
  const analyser = context.createAnalyser()
  analyser.fftSize = 1024
  context.createMediaStreamSource(stream).connect(analyser)
  const samples = new Float32Array(analyser.fftSize)
  const recorder = new MediaRecorder(stream)
  const chunks: Array<Blob> = []
  recorder.addEventListener("dataavailable", (e) => {
    if (e.data.size > 0) chunks.push(e.data)
  })
  recorder.start(250)

  const release = Effect.sync(() => {
    for (const track of stream.getTracks()) track.stop()
    void context.close()
  })
  const stopped = Effect.callback<void>((resume) => {
    if (recorder.state === "inactive") return resume(Effect.void)
    recorder.addEventListener("stop", () => resume(Effect.void), { once: true })
    recorder.stop()
  })

  return {
    level: () => {
      analyser.getFloatTimeDomainData(samples)
      let sum = 0
      for (const s of samples) sum += s * s
      return Math.min(1, Math.sqrt(Math.sqrt(sum / samples.length)) * 1.6)
    },
    finish: stopped.pipe(Effect.andThen(Effect.suspend(() => toPcm(new Blob(chunks, { type: recorder.mimeType }), context))), Effect.ensuring(release)),
    cancel: Effect.ensuring(stopped, release),
  }
})

export const insertDictation = (text: string, start: number, end: number, heard: string): { readonly text: string; readonly caret: number } => {
  const said = heard.trim()
  if (said === "") return { text, caret: end }
  const before = text.slice(0, start)
  const after = text.slice(end)
  const lead = before === "" || /\s$/.test(before) ? "" : " "
  const trail = after === "" || /^[\s.,;:!?)]/.test(after) ? "" : " "
  return { text: `${before}${lead}${said}${trail}${after}`, caret: before.length + lead.length + said.length }
}
