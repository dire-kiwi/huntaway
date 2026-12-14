import { Effect } from "effect"
import { Invalid, Status } from "@huntaway/contracts"
import type { StatusScripts } from "@huntaway/contracts"

const invalid = (field: string, reason: string) => Effect.fail(new Invalid({ field, reason }))

export const entries = (text: string): Array<string> =>
  text
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "" && !l.startsWith("#"))

const patternError = (p: string): string | null =>
  (p.startsWith("!") ? p.slice(1) : p).split("/").includes("..")
    ? `${p.startsWith("!") ? p.slice(1) : p}: patterns are relative to the repository, without ..`
    : null

const linkError = (p: string): string | null => {
  const path = p.replace(/\/+$/, "")
  if (path.startsWith("/") || p.startsWith("~")) return `${p}: folders are relative to the repository`
  const parts = path.split("/").filter((c) => c !== "" && c !== ".")
  if (parts.some((c) => c === ".." || c === ".git")) return `${p}: folders are relative to the repository, inside it, without .. or .git`
  return parts.length === 0 ? `${p}: name a folder inside the repository` : null
}

export const checkFileList = (field: "copy_files" | "link_folders", v: string | null): Effect.Effect<string, Invalid> => {
  const text = v?.trim() ?? ""
  const lines = entries(text)
  if (lines.length > 200) return invalid(field, `${field} can have at most 200 entries`)
  for (const l of lines) {
    const e = field === "link_folders" ? linkError(l) : patternError(l)
    if (e !== null) return invalid(field, `${field}: ${e}`)
  }
  return Effect.succeed(text)
}

export const checkPreviewUrl = (v: string | null): Effect.Effect<string | null, Invalid> => {
  const url = v?.trim() ?? ""
  if (url === "") return Effect.succeed(null)
  return (url.startsWith("http://") || url.startsWith("https://")) && url.includes("{pr}")
    ? Effect.succeed(url)
    : invalid("pr_preview_url", "pr_preview_url must be null or an http(s) URL with {pr} for the pull request's number")
}

export const checkName = (v: string): Effect.Effect<string, Invalid> => {
  const name = v.trim()
  if (name === "") return invalid("name", "name can't be blank")
  return Array.from(name).length > 100 ? invalid("name", "name can be at most 100 characters") : Effect.succeed(name)
}

export const checkGroupName = (v: string | null): Effect.Effect<string | null, Invalid> => {
  const name = v?.trim() ?? ""
  return Array.from(name).length > 100 ? invalid("group_name", "group_name can be at most 100 characters") : Effect.succeed(name === "" ? null : name)
}

export const checkReviewRounds = (v: number): Effect.Effect<number, Invalid> =>
  Number.isInteger(v) && v >= 0 && v <= 20 ? Effect.succeed(v) : invalid("review_rounds", "review_rounds must be a whole number from 0 to 20")

export const tidyStatusScripts = (v: StatusScripts | null): StatusScripts => {
  const out: { [K in Status]?: string } = {}
  for (const status of [...Status.literals].toSorted()) {
    const script = v?.[status]
    if (script !== undefined && script.trim() !== "") out[status] = script
  }
  return out
}
