import { parseJson, toJson } from "./components/ui/json"

const KEY = "ia.activeProfile"
const PLACES = "ia.profilePlaces"

export function loadActiveProfile(): string | null {
  try {
    return localStorage.getItem(KEY)
  } catch {
    return null
  }
}

export function saveActiveProfile(name: string) {
  try {
    localStorage.setItem(KEY, name)
  } catch {
    // ignore
  }
}

export function activeProfile(names: string[], saved: string | null, needs?: (current: string) => string | undefined): string | undefined {
  const current = saved !== null && names.includes(saved) ? saved : names[0]
  if (current === undefined) return undefined
  const want = needs?.(current)
  return want !== undefined && names.includes(want) ? want : current
}

function loadPlaces(): Record<string, string> {
  try {
    const places = parseJson(localStorage.getItem(PLACES))
    return typeof places === "object" && places !== null
      ? Object.fromEntries(Object.entries(places).filter((e): e is [string, string] => typeof e[1] === "string"))
      : {}
  } catch {
    return {}
  }
}

export function saveProfilePlace(profile: string, url: string) {
  const places = loadPlaces()
  if (places[profile] === url) return
  try {
    localStorage.setItem(PLACES, toJson({ ...places, [profile]: url }))
  } catch {
    // ignore
  }
}

export const profilePlace = (profile: string): string | undefined => loadPlaces()[profile]
