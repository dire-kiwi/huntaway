export interface Heard {
  readonly said: string
  readonly saying: string
}

export const SILENCE: Heard = { said: "", saying: "" }

const after = (before: string, more: string): string => {
  const text = more.trim()
  return text === "" ? before : before === "" || /\s$/.test(before) ? `${before}${text}` : `${before} ${text}`
}

export const hear = (heard: Heard, transcript: string, final: boolean): Heard =>
  final ? { said: after(heard.said, transcript), saying: "" } : { said: heard.said, saying: transcript.trim() }

export const dictated = (base: string, heard: Heard): string => after(after(base, heard.said), heard.saying)

export const fallsBack = (code: string): boolean => code === "language-not-supported" || code === "service-not-allowed"

const BUSY = "The phone's speech recognition is busy: try again in a moment."
const MESSAGES: Readonly<Record<string, string>> = {
  "not-allowed": "Huntaway may not use the microphone: allow it in the phone's settings.",
  "service-not-allowed": "The phone's speech recognition is turned off or missing.",
  "language-not-supported": "The phone's speech recognition doesn't have this phone's language.",
  "audio-capture": "The microphone couldn't be used.",
  network: "The phone's speech recognition couldn't reach its service.",
  busy: BUSY,
  "too-many-requests": BUSY,
  interrupted: "Something else took the microphone.",
}

export const errorMessage = (code: string, message: string): string | null =>
  code === "aborted" || code === "no-speech" || code === "speech-timeout"
    ? null
    : (MESSAGES[code] ?? (message.trim() || "The phone's speech recognition failed."))

export const languageOf = (locale: string | undefined): string => {
  const tag = (locale ?? "").trim().replaceAll("_", "-")
  return /^[a-z]{2,3}(-[a-z0-9]+)*$/i.test(tag) ? tag : "en-US"
}
