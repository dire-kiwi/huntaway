import { Effect } from "effect"
import type { FileSystem, PlatformError } from "effect"
import type { Project } from "@huntaway/contracts"
import { entries } from "../../projects/checks.ts"
import type { GitShape } from "../Git.ts"
import { pathStartsWith, samePath, stripPathPrefix } from "../paths.ts"
import { fail, fromGit, orFail } from "./failed.ts"

export const INCLUDE_FILE = ".worktreeinclude"

export interface Report {
  readonly copied: Array<string>
  readonly linked: Array<string>
  readonly existing: Array<string>
  readonly skipped: Array<string>
  includeFile: boolean
}

const pluralN = (n: number) => (n === 1 ? "" : "s")
const sentence = (s: string) => (s === "" ? "" : `${s.charAt(0).toUpperCase()}${s.slice(1)}`)

export const reportEvent = (r: Report): readonly ["info" | "warn", string, string] | null => {
  const c = r.copied.length
  const l = r.linked.length
  const s = r.skipped.length
  if (c + l + r.existing.length + s === 0 && !r.includeFile) return null
  const parts: Array<string> = []
  if (c > 0 || l === 0) parts.push(`Copied ${c} file${pluralN(c)}`)
  if (l > 0) parts.push(`linked ${l} folder${pluralN(l)}`)
  const text = `${sentence(parts.join(" and "))} from the repository${s > 0 ? ` (${s} left out)` : ""}`
  const detail = [
    ...(r.includeFile ? [`Read ${INCLUDE_FILE}`] : []),
    ...r.copied.map((p) => `copied ${p}`),
    ...r.linked.map((p) => `linked ${p}`),
    ...r.existing.map((p) => `already there: ${p}`),
    ...r.skipped.map((p) => `left out: ${p}`),
  ]
  return [s > 0 ? "warn" : "info", text, detail.join("\n")]
}

export const checkPattern = (p: string): string | null => {
  const q = p.startsWith("!") ? p.slice(1) : p
  return q.split("/").includes("..") ? `${q}: patterns are relative to the repository, without ..` : null
}

export const linkPath = (p: string): { readonly ok: string } | { readonly err: string } => {
  const path = p.replace(/\/+$/, "")
  if (path.startsWith("/") || p.startsWith("~")) return { err: `${p}: folders are relative to the repository` }
  const out: Array<string> = []
  for (const c of path.split("/")) {
    if (c === "" || c === ".") continue
    if (c === ".." || c === ".git") return { err: `${p}: folders are relative to the repository, inside it, without .. or .git` }
    out.push(c)
  }
  return out.length === 0 ? { err: `${p}: name a folder inside the repository` } : { ok: out.join("/") }
}

const components = (p: string) => p.split("/").filter((c) => c !== "" && c !== ".")
const isLiteral = (p: string) => !p.startsWith("!") && !/[*?[\\]/.test(p)

export const literalMatches = (p: string, f: string): boolean => {
  const name = p.replace(/\/+$/, "")
  const want = components(name.replace(/^\/+/, ""))
  const fc = components(f)
  const starts = (from: number) => want.length <= fc.length - from && want.every((c, i) => fc[from + i] === c)
  if (name.includes("/")) return starts(0)
  for (let skip = 0; skip < fc.length; skip++) if (starts(skip)) return true
  return false
}

const join = (a: string, b: string) => (b === "" ? a : `${a.replace(/\/+$/, "")}/${b}`)
const dirname = (p: string) => {
  const i = p.replace(/\/+$/, "").lastIndexOf("/")
  return i <= 0 ? "/" : p.slice(0, i)
}
const ioText = (e: PlatformError.PlatformError) => e.message
const notFound = (e: PlatformError.PlatformError) => e.reason._tag === "NotFound"

export interface FilesDeps {
  readonly git: GitShape
  readonly fs: FileSystem.FileSystem
}

const lstat = (fs: FileSystem.FileSystem, path: string) =>
  fs.lstat(path).pipe(
    Effect.map((info) => ({ ok: info }) as const),
    Effect.catch((e) => Effect.succeed(notFound(e) ? ({ ok: null } as const) : ({ err: e } as const))),
  )

const isDir = (fs: FileSystem.FileSystem, p: string) =>
  fs.stat(p).pipe(
    Effect.map((i) => i.type === "Directory"),
    Effect.orElseSucceed(() => false),
  )

const realPath = (fs: FileSystem.FileSystem, p: string) => fs.realPath(p).pipe(Effect.orElseSucceed(() => null))

const symlinkIn = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, top: string, rel: string) {
  let path = top
  const cs = components(rel)
  for (let i = 0; i < cs.length; i++) {
    path = join(path, cs[i] ?? "")
    const m = yield* lstat(fs, path)
    if ("err" in m) return `can't read it (${ioText(m.err)})`
    if (m.ok === null) return null
    if (m.ok.type === "SymbolicLink") return i + 1 === cs.length ? "a symbolic link" : `${stripPathPrefix(path, top) ?? path} is a symbolic link`
  }
  return null
})

const notAFolder = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, wt: string, rel: string) {
  let dir = wt
  for (const c of components(rel).slice(0, -1)) {
    dir = join(dir, c)
    const m = yield* lstat(fs, dir)
    if ("err" in m || m.ok === null) return null
    if (m.ok.type !== "Directory") return `${stripPathPrefix(dir, wt) ?? dir} in the worktree isn't a folder`
  }
  return null
})

const makeParents = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, wt: string, rel: string) {
  let dir = wt
  for (const c of components(rel).slice(0, -1)) {
    dir = join(dir, c)
    const m = yield* lstat(fs, dir)
    if ("err" in m) return `checking ${dir} failed (${ioText(m.err)})`
    if (m.ok === null) {
      const made = yield* Effect.result(fs.makeDirectory(dir))
      if (made._tag === "Failure") return `creating ${dir} failed (${ioText(made.failure)})`
      continue
    }
    if (m.ok.type !== "Directory") return `${stripPathPrefix(dir, wt) ?? dir} in the worktree isn't a folder`
  }
  return null
})

const isIgnored = (g: GitShape, dir: string, rel: string) =>
  g.run(dir, ["check-ignore", "-q", "--", rel]).pipe(
    Effect.map((o) => o.ok),
    Effect.orElseSucceed(() => false),
  )

const ignored = Effect.fnUntraced(function* (g: GitShape, dir: string, files: ReadonlyArray<string>) {
  if (files.length === 0) return new Set<string>()
  const out = yield* g.run(dir, ["check-ignore", "-z", "--stdin"], { stdin: files.map((f) => `${f}\0`).join("") }).pipe(Effect.mapError(fromGit))
  if (!out.ok && out.code !== 1) return yield* fail(`git check-ignore failed: ${out.stderr.trim()}`)
  return new Set(out.stdout.split("\0").filter((p) => p !== ""))
})

const includeFile = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, top: string) {
  const path = join(top, INCLUDE_FILE)
  const meta = yield* lstat(fs, path)
  if ("err" in meta) return { err: `can't read it (${ioText(meta.err)})` } as const
  if (meta.ok === null) return { ok: null } as const
  if (meta.ok.type === "SymbolicLink") return { err: "a symbolic link" } as const
  if (meta.ok.type !== "File") return { err: "not a file" } as const
  if (Number(meta.ok.size) > 64 * 1024) return { err: "bigger than 64 KiB" } as const
  const text = yield* Effect.result(fs.readFileString(path))
  return text._tag === "Failure" ? ({ err: `can't read it (${ioText(text.failure)})` } as const) : ({ ok: text.success } as const)
})

const copyOne = Effect.fnUntraced(function* (fs: FileSystem.FileSystem, top: string, canonTop: string, wt: string, rel: string) {
  const sym = yield* symlinkIn(fs, top, rel)
  if (sym !== null) return { err: sym } as const
  const src = join(top, rel)
  const meta = yield* lstat(fs, src)
  if ("err" in meta) return { err: `can't read it (${ioText(meta.err)})` } as const
  if (meta.ok === null) return { err: "can't read it (not found)" } as const
  if (meta.ok.type !== "File") return { err: "not a file" } as const
  const real = yield* realPath(fs, src)
  if (real === null || !pathStartsWith(real, canonTop)) return { err: "not in the repository" } as const
  const dest = join(wt, rel)
  const there = yield* lstat(fs, dest)
  if (!("err" in there) && there.ok !== null) return { ok: false } as const
  const made = yield* makeParents(fs, wt, rel)
  if (made !== null) return { err: made } as const
  const copied = yield* Effect.result(fs.copyFile(src, dest))
  return copied._tag === "Failure" ? ({ err: `copying it failed (${ioText(copied.failure)})` } as const) : ({ ok: true } as const)
})

const copy = Effect.fnUntraced(function* (
  deps: FilesDeps,
  report: Report,
  top: string,
  canonTop: string,
  worktrees: string | null,
  wt: string,
  patterns: ReadonlyArray<string>,
  links: ReadonlyArray<string>,
) {
  const { git: g, fs } = deps
  const out = yield* orFail(g.ok(top, ["ls-files", "-z", "--others", "--ignored", ...patterns.flatMap((p) => ["-x", p])]))
  const found = out.split("\0").filter((p) => p !== "" && !p.endsWith("/"))
  for (const p of patterns.filter(isLiteral)) {
    if (!found.some((f) => literalMatches(p, f))) {
      const why = (yield* fs.exists(join(top, p.replace(/^\/+/, ""))).pipe(Effect.orElseSucceed(() => false)))
        ? "tracked by git, not copied"
        : "not in the repository"
      report.skipped.push(`${p}: ${why}`)
    }
  }
  const wanted: Array<string> = []
  for (const f of found) {
    let linked = false
    for (const l of links) if (pathStartsWith(f, l) && (yield* isDir(fs, join(top, l)))) linked = true
    if (linked || (worktrees !== null && pathStartsWith(join(canonTop, f), worktrees))) continue
    const why = yield* notAFolder(fs, wt, f)
    if (why !== null) report.skipped.push(`${f}: ${why}`)
    else wanted.push(f)
  }
  const inRepo = yield* ignored(g, top, wanted)
  const inWt = yield* ignored(g, wt, wanted)
  const notIgnored: Array<string> = []
  const todo: Array<string> = []
  for (const f of wanted) {
    if (!inRepo.has(f)) notIgnored.push(f)
    else if (!inWt.has(f)) report.skipped.push(`${f}: not ignored by git on the task's branch`)
    else todo.push(f)
  }
  if (notIgnored.length > 0) {
    const n = notIgnored.length
    report.skipped.push(
      `${n} matching file${pluralN(n)} git doesn't ignore (only ignored files are copied): ${notIgnored.slice(0, 10).join(", ")}${n > 10 ? ` and ${n - 10} more` : ""}`,
    )
  }
  for (const f of todo) {
    const r = yield* copyOne(fs, top, canonTop, wt, f)
    if ("err" in r) report.skipped.push(`${f}: ${r.err}`)
    else if (r.ok) report.copied.push(f)
    else report.existing.push(f)
  }
})

const EXCLUDE_HEADER =
  "# Folders Huntaway links into task worktrees (a project's Folders to link). Git doesn't take a\n" +
  "# symbolic link for a folder, so a `name/` pattern doesn't ignore the link.\n"

const exclude = Effect.fnUntraced(function* (deps: FilesDeps, wt: string, rel: string) {
  const { git: g, fs } = deps
  const file = (yield* g.ok(wt, ["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]).pipe(Effect.mapError(fromGit))).trim()
  let line = "/"
  for (const ch of rel) line += "\\*?[".includes(ch) ? `\\${ch}` : ch
  if (line.endsWith(" ")) line = `${line.slice(0, -1)}\\ `
  const text = yield* fs.readFileString(file).pipe(Effect.catch((e) => (notFound(e) ? Effect.succeed("") : fail(`reading ${file}: ${ioText(e)}`))))
  if (text.split("\n").includes(line)) return
  let add = text !== "" && !text.endsWith("\n") ? "\n" : ""
  if (!text.includes(EXCLUDE_HEADER)) add += EXCLUDE_HEADER
  add += `${line}\n`
  yield* fs.makeDirectory(dirname(file), { recursive: true }).pipe(Effect.ignore)
  yield* fs.writeFileString(file, add, { flag: "a" }).pipe(Effect.catch((e) => fail(`adding to ${file}: ${ioText(e)}`)))
})

const RECORD = "huntaway-links"
const recordFile = (g: GitShape, wt: string) => g.ok(wt, ["rev-parse", "--absolute-git-dir"]).pipe(Effect.map((d) => join(d.trim(), RECORD)))

const record = Effect.fnUntraced(function* (deps: FilesDeps, wt: string, rel: string) {
  const file = yield* recordFile(deps.git, wt)
  const text = yield* deps.fs.readFileString(file).pipe(Effect.orElseSucceed(() => ""))
  if (!text.split("\n").includes(rel)) yield* deps.fs.writeFileString(file, `${rel}\n`, { flag: "a" })
})

const recorded = Effect.fnUntraced(function* (deps: FilesDeps, wt: string) {
  const file = yield* recordFile(deps.git, wt).pipe(Effect.orElseSucceed(() => null))
  if (file === null) return []
  const text = yield* deps.fs.readFileString(file).pipe(Effect.orElseSucceed(() => ""))
  return text.split("\n").filter((p) => p !== "" && !p.startsWith("/") && p.split("/").every((c) => c !== "" && c !== "." && c !== ".." && c !== ".git"))
})

const link = Effect.fnUntraced(function* (deps: FilesDeps, top: string, canonTop: string, wt: string, rel: string) {
  const { git: g, fs } = deps
  const sym = yield* symlinkIn(fs, top, rel)
  if (sym !== null) return { err: sym } as const
  const src = join(top, rel)
  const m = yield* lstat(fs, src)
  if ("err" in m) return { err: `can't read it (${ioText(m.err)})` } as const
  if (m.ok === null) return { err: "not in the repository" } as const
  if (m.ok.type !== "Directory") return { err: "not a folder" } as const
  const real = yield* realPath(fs, src)
  if (real === null) return { err: "can't read it" } as const
  if (!pathStartsWith(real, canonTop) || samePath(real, canonTop)) return { err: "not in the repository" } as const
  const w = yield* realPath(fs, wt)
  if (w !== null && pathStartsWith(w, real)) return { err: "the worktree is inside it" } as const
  const tracked = yield* g.run(top, ["ls-files", "-z", "--", `:(literal)${rel}`]).pipe(Effect.result)
  if (tracked._tag === "Failure") return { err: tracked.failure.reason } as const
  if (!tracked.success.ok) return { err: `git ls-files failed: ${tracked.success.stderr.trim()}` } as const
  if (tracked.success.stdout !== "") return { err: "git tracks files in it" } as const
  if (!(yield* isIgnored(g, top, rel))) return { err: "not ignored by git" } as const
  const dest = join(wt, rel)
  const there = yield* lstat(fs, dest)
  if (!("err" in there) && there.ok !== null) return { ok: null } as const
  const made = yield* makeParents(fs, wt, rel)
  if (made !== null) return { err: made } as const
  const linked = yield* Effect.result(fs.symlink(src, dest))
  if (linked._tag === "Failure") return { err: `linking it failed (${ioText(linked.failure)})` } as const
  if (!(yield* isIgnored(g, wt, rel))) {
    const excluded = yield* Effect.result(exclude(deps, wt, rel))
    if (excluded._tag === "Failure" || !(yield* isIgnored(g, wt, rel))) {
      yield* fs.remove(dest).pipe(Effect.ignore)
      const why = excluded._tag === "Failure" ? excluded.failure.reason : "the repository's .gitignore files say not to ignore it"
      return { err: `the link would be an untracked file in the worktree (${why})` } as const
    }
  }
  yield* record(deps, wt, rel).pipe(Effect.catch((e) => Effect.logWarning(`recording the link ${rel} in ${wt}: ${e.message}`)))
  return { ok: src } as const
})

export const bringIn = Effect.fnUntraced(function* (
  deps: FilesDeps,
  project: Pick<Project, "repo_path" | "copy_files" | "link_folders" | "worktrees_root">,
  wt: string,
) {
  const { git: g, fs } = deps
  const report: Report = { copied: [], linked: [], existing: [], skipped: [], includeFile: false }
  const top = (yield* g.ok(project.repo_path, ["rev-parse", "--show-toplevel"]).pipe(Effect.mapError(fromGit))).trim()
  const canonTop = yield* realPath(fs, top)
  if (canonTop === null) return yield* fail(`resolving ${top}: No such file or directory`)
  const links: Array<string> = []
  for (const l of entries(project.link_folders)) {
    const r = linkPath(l)
    if ("ok" in r) links.push(r.ok)
    else report.skipped.push(r.err)
  }
  const patterns = entries(project.copy_files)
  const inc = yield* includeFile(fs, top)
  if ("ok" in inc) {
    if (inc.ok !== null) {
      report.includeFile = true
      patterns.push(...entries(inc.ok))
    }
  } else report.skipped.push(`${INCLUDE_FILE}: ${inc.err}, not read`)
  const usable = patterns.filter((p) => {
    const e = checkPattern(p)
    if (e !== null) report.skipped.push(e)
    return e === null
  })
  if (usable.some((p) => !p.startsWith("!"))) yield* copy(deps, report, top, canonTop, yield* realPath(fs, project.worktrees_root), wt, usable, links)
  for (const rel of links) {
    const r = yield* link(deps, top, canonTop, wt, rel)
    if ("err" in r) report.skipped.push(`${rel}: ${r.err}`)
    else if (r.ok === null) report.existing.push(rel)
    else report.linked.push(`${rel} -> ${r.ok}`)
  }
  return report
})

export const relink = Effect.fnUntraced(function* (deps: FilesDeps, wt: string, linkFolders: string, map: (p: string) => string | null) {
  const { fs } = deps
  const links = yield* recorded(deps, wt)
  for (const l of entries(linkFolders)) {
    const r = linkPath(l)
    if ("ok" in r) links.push(r.ok)
  }
  for (const rel of [...new Set(links)].toSorted()) {
    if ((yield* notAFolder(fs, wt, rel)) !== null) continue
    const dest = join(wt, rel)
    const old = yield* fs.readLink(dest).pipe(Effect.orElseSucceed(() => null))
    if (old === null) continue
    const neu = map(old)
    if (neu === null || samePath(neu, old)) continue
    yield* fs.remove(dest).pipe(
      Effect.andThen(fs.symlink(neu, dest)),
      Effect.catch((e) => Effect.logWarning(`pointing ${dest} at ${neu}: ${ioText(e)}`)),
    )
  }
})
