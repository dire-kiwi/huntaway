import { BrowserKeyValueStore } from "@effect/platform-browser"
import { Option, Schema } from "effect"
import { Atom } from "effect/reactivity"

export const storageRuntime = Atom.runtime(BrowserKeyValueStore.layerLocalStorage)

export const stored = <S extends Schema.ConstraintCodec<unknown, unknown>>(key: string, schema: S, fallback: S["Type"]): Atom.Writable<S["Type"]> =>
  Atom.kvs({ runtime: storageRuntime, key, schema, defaultValue: () => fallback })

export function loadStorage(key: string): string | null {
  try {
    return window.localStorage.getItem(key)
  } catch {
    return null
  }
}

export function saveStorage(key: string, value: string | null): boolean {
  try {
    if (value === null) window.localStorage.removeItem(key)
    else window.localStorage.setItem(key, value)
    return true
  } catch {
    return false
  }
}

export function storedBare<A extends string, F extends A | null>(key: string, schema: Schema.Schema<A>, fallback: F): Atom.Writable<A | F> {
  const valid = Schema.is(schema)
  return Atom.writable(
    () => {
      const raw = loadStorage(key)
      return raw !== null && valid(raw) ? raw : fallback
    },
    (ctx, value: A | F) => {
      saveStorage(key, value)
      ctx.setSelf(value)
    },
  )
}

export function storedWithUnsaved<A, I>(
  schema: Schema.Codec<A, I>,
  fallback: A,
  isEmpty: (value: A) => boolean,
): readonly [(key: string) => Atom.Writable<A>, (key: string) => Atom.Writable<boolean>] {
  const json = Schema.fromJsonString(schema)
  const decode = Schema.decodeUnknownOption(json)
  const encode = Schema.encodeOption(json)
  const unsaved = Atom.family((_key: string) => Atom.make(false).pipe(Atom.keepAlive))
  const atom = Atom.family((key: string) =>
    Atom.writable(
      () => Option.getOrElse(decode(loadStorage(key)), () => fallback),
      (ctx, value: A) => {
        const raw = isEmpty(value) ? null : Option.getOrElse(encode(value), () => "")
        ctx.set(unsaved(key), !saveStorage(key, raw))
        ctx.setSelf(value)
      },
    ).pipe(Atom.keepAlive),
  )
  return [atom, unsaved]
}
