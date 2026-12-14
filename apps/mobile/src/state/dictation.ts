import { useAtomValue } from "@effect/atom-react"
import { Effect } from "effect"
import { Atom } from "effect/reactivity"
import { useFocusEffect } from "expo-router"
import { ExpoSpeechRecognitionModule as Speech } from "expo-speech-recognition"
import { useCallback, useEffect, useId, useRef, useState } from "react"
import { Platform } from "react-native"
import { dictated, errorMessage, fallsBack, type Heard, hear, languageOf, SILENCE } from "../logic/dictation"
import { nowMillis, registry, runExit } from "./core"

type Phase = "asking" | "starting" | "listening" | "stopping" | "dropped"
type Session = {
  readonly owner: string
  readonly since: number
  readonly base: string
  readonly heard: Heard
  readonly write: (t: string) => void
  readonly phase: Phase
  readonly onDevice: boolean
  readonly again: boolean
}
export type Dictation = {
  readonly available: boolean
  readonly phase: "starting" | "listening" | "stopping" | null
  readonly error: string | null
  readonly toggle: (t: string) => void
  readonly edited: (t: string) => void
  readonly drop: () => void
}

const sessionAtom = Atom.make<Session | null>(null).pipe(Atom.keepAlive)
const errorOf = Atom.family((_owner: string) => Atom.make<string | null>(null).pipe(Atom.keepAlive))
const CONTINUOUS = !(Platform.OS === "android" && typeof Platform.Version === "number" && Platform.Version < 33)
const tryBool = (fn: () => boolean): boolean => {
  try {
    return fn()
  } catch {
    return false
  }
}
export const canDictate = (): boolean => tryBool(() => Speech.isRecognitionAvailable())

const fail = (s: Session, msg: string): void => {
  registry.set(errorOf(s.owner), msg)
  registry.set(sessionAtom, null)
}

function begin(s: Session): void {
  try {
    Speech.start({
      lang: languageOf(Intl.DateTimeFormat().resolvedOptions().locale),
      interimResults: true,
      maxAlternatives: 1,
      continuous: CONTINUOUS,
      requiresOnDeviceRecognition: s.onDevice,
      addsPunctuation: true,
      iosTaskHint: "dictation",
    })
  } catch {
    fail(s, "The phone's speech recognition couldn't start.")
  }
}

const endsSoon = (since: number): void =>
  runExit(Effect.sleep("3 seconds"), () => {
    const s = registry.get(sessionAtom)
    if (s && s.since === since && (s.phase === "stopping" || s.phase === "dropped")) registry.set(sessionAtom, null)
  })

let subscribed = false
function subscribe(): void {
  if (subscribed) return
  subscribed = true
  Speech.addListener("start", () => {
    const s = registry.get(sessionAtom)
    if (s?.phase === "starting") registry.set(sessionAtom, { ...s, phase: "listening" })
  })
  Speech.addListener("result", (e) => {
    const s = registry.get(sessionAtom)
    const transcript = e.results[0]?.transcript
    if (!s || s.phase === "dropped" || s.phase === "asking" || transcript === undefined) return
    const heard = hear(s.heard, transcript, e.isFinal)
    registry.set(sessionAtom, { ...s, heard })
    s.write(dictated(s.base, heard))
  })
  Speech.addListener("error", (e) => {
    const s = registry.get(sessionAtom)
    if (!s || s.phase === "dropped" || s.phase === "asking") return
    if (s.onDevice && !s.again && fallsBack(e.error)) return registry.set(sessionAtom, { ...s, again: true })
    registry.set(errorOf(s.owner), errorMessage(e.error, e.message))
  })
  Speech.addListener("end", () => {
    const s = registry.get(sessionAtom)
    if (!s || s.phase === "asking") return
    if (!s.again || s.phase === "dropped" || s.phase === "stopping") return registry.set(sessionAtom, null)
    const next: Session = { ...s, phase: "starting", onDevice: false, again: false, heard: hear(s.heard, s.heard.saying, true) }
    registry.set(sessionAtom, next)
    begin(next)
  })
}

function start(owner: string, base: string, write: (text: string) => void): void {
  if (registry.get(sessionAtom) !== null) return registry.set(errorOf(owner), "The microphone is still busy: try again in a moment.")
  registry.set(errorOf(owner), null)
  const since = nowMillis()
  registry.set(sessionAtom, { owner, since, base, heard: SILENCE, write, phase: "asking", onDevice: false, again: false })
  subscribe()
  const asked = (granted: boolean): void => {
    const s = registry.get(sessionAtom)
    if (!s || s.since !== since || s.phase !== "asking") return
    if (!granted) return fail(s, "Huntaway may not use the microphone: allow it in the phone's settings.")
    const next: Session = { ...s, phase: "starting", onDevice: tryBool(() => Speech.supportsOnDeviceRecognition()) }
    registry.set(sessionAtom, next)
    begin(next)
  }
  void Speech.requestPermissionsAsync().then(
    (p) => asked(p.granted),
    () => asked(false),
  )
}

function endSession(s: Session, next: "stopping" | "dropped"): void {
  if (s.phase === "asking") return registry.set(sessionAtom, null)
  registry.set(sessionAtom, { ...s, phase: next })
  if (next === "stopping") Speech.stop()
  else Speech.abort()
  endsSoon(s.since)
}

function drop(owner: string): void {
  const s = registry.get(sessionAtom)
  if (s && s.owner === owner && s.phase !== "dropped") endSession(s, "dropped")
}

export function useDictation(onText: (text: string) => void): Dictation {
  const owner = useId()
  const session = useAtomValue(sessionAtom)
  const error = useAtomValue(errorOf(owner))
  const [available] = useState(canDictate)
  const write = useRef(onText)
  useEffect(() => {
    write.current = onText
  })
  useFocusEffect(useCallback(() => () => drop(owner), [owner]))
  const mine = session && session.owner === owner && session.phase !== "dropped" ? session : null
  return {
    available,
    phase: !mine || mine.phase === "dropped" ? null : mine.phase === "asking" ? "starting" : mine.phase,
    error,
    toggle: (text) => {
      const now = registry.get(sessionAtom)
      if (now && now.owner === owner) {
        if (now.phase === "asking" || now.phase === "starting" || now.phase === "listening") endSession(now, "stopping")
        return
      }
      start(owner, text, (heard) => write.current(heard))
    },
    edited: (text) => {
      const now = registry.get(sessionAtom)
      if (now && now.owner === owner && text !== dictated(now.base, now.heard)) drop(owner)
    },
    drop: () => drop(owner),
  }
}
