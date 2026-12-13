import type { GitCommit, GitFile, GitStash } from "@huntaway/contracts"
import { lines } from "../paths.ts"

export const MAX_DIFF = 4 * 1024 * 1024
export const MAX_FILES = 5000
export const MAX_COMMITS = 300
export const BASE_COMMITS = 30

export const splitn = (s: string, n: number, sep: string): Array<string> => {
  const parts: Array<string> = []
  let rest = s
  while (parts.length < n - 1) {
    const k = rest.indexOf(sep)
    if (k < 0) break
    parts.push(rest.slice(0, k))
    rest = rest.slice(k + sep.length)
  }
  parts.push(rest)
  return parts
}

const toInt = (s: string): number => (/^[+-]?\d+$/.test(s) ? Number(s) : 0)
const parseU32 = (s: string): number => (/^\+?\d+$/.test(s) && Number(s) <= 0xffffffff ? Number(s) : 0)
const side = (c: string) => (c === "." ? " " : c)

export interface Status {
  readonly head: string | null
  readonly branch: string | null
  readonly upstream: string | null
  readonly ahead: number
  readonly behind: number
  readonly files: ReadonlyArray<GitFile>
  readonly truncated: boolean
}

export const parseStatus = (out: string): Status => {
  let head: string | null = null
  let branch: string | null = null
  let upstream: string | null = null
  let ahead = 0
  let behind = 0
  let truncated = false
  const files: Array<GitFile> = []
  const recs = out.split("\0")
  for (let i = 0; i < recs.length; i++) {
    const rec = recs[i] ?? ""
    if (rec.startsWith("# ")) {
      const h = rec.slice(2)
      const sp = h.indexOf(" ")
      const [k, v] = sp >= 0 ? [h.slice(0, sp), h.slice(sp + 1)] : [h, ""]
      if (k === "branch.oid" && v !== "(initial)") head = v
      else if (k === "branch.head" && v !== "(detached)") branch = v
      else if (k === "branch.upstream") upstream = v
      else if (k === "branch.ab") {
        for (const n of v.split(" ")) {
          if (n.startsWith("+")) ahead = parseU32(n.slice(1))
          else if (n.startsWith("-")) behind = parseU32(n.slice(1))
        }
      }
      continue
    }
    let xy: string
    let path: string
    let orig: string | null = null
    const first = rec[0]
    if (first === "1" || first === "2" || first === "u") {
      const parts = splitn(rec, first === "1" ? 9 : first === "2" ? 10 : 11, " ")
      if (parts.length < 3) continue
      xy = parts[1] ?? ""
      path = parts[parts.length - 1] ?? ""
      if (first === "2") {
        orig = i + 1 < recs.length ? (recs[i + 1] ?? null) : null
        i++
      }
    } else if (first === "?") {
      xy = "??"
      path = rec.slice(2)
    } else continue
    if (files.length >= MAX_FILES) {
      truncated = true
      continue
    }
    const c = Array.from(xy)
    files.push({ path, orig_path: orig, x: side(c[0] ?? " "), y: side(c[1] ?? " ") })
  }
  return { head, branch, upstream, ahead, behind, files, truncated }
}

export const parseLog = (out: string, onBranch: boolean, unpushed: ReadonlySet<string>): Array<GitCommit> =>
  lines(out).flatMap((l) => {
    const parts = splitn(l, 4, "\x1f")
    if (parts.length !== 4) return []
    const [sha = "", author = "", time = "", subject = ""] = parts
    return [{ sha, author, time: toInt(time), subject, on_branch: onBranch, unpushed: unpushed.has(sha) }]
  })

export const LOG_FORMAT = "--format=%H%x1f%an%x1f%at%x1f%s"
export const STASH_FORMAT = "--format=%H%x1f%ct%x1f%gs"
export const SHOW_FORMAT = "--format=%H%x1f%an%x1f%ae%x1f%at%x1f%B"

export const parseStashes = (out: string): Array<GitStash> =>
  lines(out).flatMap((l, index) => {
    const parts = splitn(l, 3, "\x1f")
    if (parts.length !== 3) return []
    const [sha = "", time = "", subject = ""] = parts
    return [{ index, sha, time: toInt(time), subject }]
  })

export const parseShown = (out: string) => {
  const parts = splitn(out, 5, "\x1f")
  if (parts.length !== 5) return null
  const [sha = "", author = "", email = "", time = "", message = ""] = parts
  return { sha, author, email, time: toInt(time), message: message.trimEnd() }
}

export const numstatPaths = (out: string): Array<string> => {
  const paths: Array<string> = []
  const records = out.split("\0")
  for (let i = 0; i < records.length; i++) {
    const p = splitn(records[i] ?? "", 3, "\t")[2]
    if (p === "") {
      paths.push(...records.slice(i + 1, i + 3))
      i += Math.min(2, records.length - i - 1)
    } else if (p !== undefined) paths.push(p)
  }
  return paths
}

export const listed = (out: string, paths: ReadonlyArray<string>): Array<string> => {
  const have = new Set(out.split("\0"))
  return paths.filter((p) => have.has(p))
}

export const badPath = (p: string): string | null =>
  p === "" || p.startsWith("/") || p.split("/").some((c) => c === "..") ? `not a path in the repository: ${p}` : null

export const badRev = (rev: string): string | null => (rev.length < 4 || rev.length > 64 || !/^[0-9a-fA-F]+$/.test(rev) ? `not a commit hash: ${rev}` : null)

export const outsideFolder = (p: string, folder: string): string | null =>
  p.startsWith(folder) || p === folder.replace(/\/+$/, "") ? null : `${p} isn't in the project's folder (${folder})`

export const withPaths = (args: ReadonlyArray<string>, paths: ReadonlyArray<string>): Array<string> => ["--literal-pathspecs", ...args, "--", ...paths]

export const REPO_STATES = [
  ["rebase-merge", "rebasing"],
  ["rebase-apply", "rebasing"],
  ["MERGE_HEAD", "merging"],
  ["CHERRY_PICK_HEAD", "cherry-picking"],
  ["REVERT_HEAD", "reverting"],
] as const
