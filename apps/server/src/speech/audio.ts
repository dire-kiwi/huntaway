import { SPEECH_MAX_SECONDS, SPEECH_MIN_SECONDS, SPEECH_SAMPLE_RATE } from "@huntaway/contracts"

export const MAX_PCM_BYTES = SPEECH_SAMPLE_RATE * SPEECH_MAX_SECONDS * 2
export const MIN_PCM_BYTES = Math.ceil(SPEECH_SAMPLE_RATE * SPEECH_MIN_SECONDS) * 2

export const pcmProblem = (bytes: Uint8Array): string | null => {
  if (bytes.byteLength === 0) return "the recording is empty"
  if (bytes.byteLength % 2 !== 0) return "the recording isn't 16-bit PCM"
  if (bytes.byteLength < MIN_PCM_BYTES) return "the recording is too short"
  return bytes.byteLength > MAX_PCM_BYTES ? `the recording is longer than ${SPEECH_MAX_SECONDS / 60} minutes` : null
}

export const pcmToFloat = (bytes: Uint8Array): Float32Array => {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const out = new Float32Array(Math.floor(bytes.byteLength / 2))
  for (let i = 0; i < out.length; i++) out[i] = view.getInt16(i * 2, true) / 32768
  return out
}

const FRAME = SPEECH_SAMPLE_RATE / 50

export const splitAtPauses = (pcm: Float32Array, max: number): ReadonlyArray<Float32Array> => {
  const pieces: Array<Float32Array> = []
  let start = 0
  while (pcm.length - start > max) {
    let cut = start + max
    let quietest = Number.POSITIVE_INFINITY
    for (let at = start + Math.floor(max * 0.6); at <= start + max - FRAME; at += FRAME) {
      let energy = 0
      for (let i = at; i < at + FRAME; i++) energy += (pcm[i] ?? 0) ** 2
      if (energy < quietest) {
        quietest = energy
        cut = at + FRAME / 2
      }
    }
    pieces.push(pcm.subarray(start, cut))
    start = cut
  }
  if (start < pcm.length) pieces.push(pcm.subarray(start))
  return pieces
}

export const joinTexts = (texts: ReadonlyArray<string>): string =>
  texts
    .map((t) => t.trim())
    .filter(Boolean)
    .join(" ")
