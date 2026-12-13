import { useAtomValue } from "@effect/atom-react"
import { holdsProjects, mutate, query, type QueryResult } from "@huntaway/client"
import { AgentConfigId, type DirListing, type GithubRepo, type GithubRepoList } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Effect, Exit, Fiber } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { Archive, ArrowUp, Check, Folder, FolderGit2, GitFork, Globe, Loader2, Lock } from "lucide-react"
import { useEffect, useEffectEvent, useRef, useState, type KeyboardEvent } from "react"
import { board, useBoard } from "../../state/board"
import { useAction } from "../../state/mutation"
import { navigate } from "../../state/route"
import { after } from "../../state/timers"
import { defaultAgentHost, profileNames, useShallow } from "../boardHelpers"
import { Button, Field, Input, Modal, ModalFooter, resultError, resultValue, timeAgo } from "../ui"
import { ConfigPicker } from "./ClaudeConfigs"
import { HostSelect } from "./hosts/profileFields"
import { SaveFooter, SelectField, TextField } from "./parts"
import { clonePath, defaultCloneDir, filterRepos, loadProjectSource, mergeRepos, repoFromInput, saveProjectSource, type ProjectSource } from "./repoSource"

const lastPart = (path: string) => path.split("/").findLast((p) => p !== "")
const withSlash = (p: string) => (p.endsWith("/") ? p : p + "/")

function commonPrefix(names: string[]) {
  let out = names[0] ?? ""
  for (const n of names) while (!n.startsWith(out)) out = out.slice(0, -1)
  return out
}

const noListing: Atom.Atom<QueryResult<"host.listDirs">> = Atom.make(AsyncResult.initial())
const noSearch: Atom.Atom<QueryResult<"profiles.githubRepos">> = Atom.make(AsyncResult.initial())

type RepoChoice = Pick<GithubRepo, "full_name" | "name">

function useListActive(resetKey: string) {
  const [active, setActive] = useState(-1)
  const [key, setKey] = useState(resetKey)
  const listRef = useRef<HTMLDivElement>(null)
  if (key !== resetKey) {
    setKey(resetKey)
    setActive(-1)
  }
  useEffect(() => {
    listRef.current?.querySelector(`[data-index="${active}"]`)?.scrollIntoView({ block: "nearest" })
  }, [active])
  return { active, setActive, listRef }
}

function GithubMark({ size = 12, className }: { size?: number | undefined; className?: string | undefined }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden className={clsx("shrink-0", className)}>
      <path d="M8 0c4.42 0 8 3.58 8 8a8.013 8.013 0 0 1-5.45 7.59c-.4.08-.55-.17-.55-.38 0-.27.01-1.13.01-2.2 0-.75-.25-1.23-.54-1.48 1.78-.2 3.65-.88 3.65-3.95 0-.88-.31-1.59-.82-2.15.08-.2.36-1.02-.08-2.12 0 0-.67-.22-2.2.82-.64-.18-1.32-.27-2-.27-.68 0-1.36.09-2 .27-1.53-1.03-2.2-.82-2.2-.82-.44 1.1-.16 1.92-.08 2.12-.51.56-.82 1.28-.82 2.15 0 3.06 1.86 3.75 3.64 3.95-.23.2-.44.55-.51 1.07-.46.21-1.61.55-2.33-.66-.15-.24-.6-.83-1.23-.82-.67.01-.27.38.01.53.34.19.73.9.82 1.13.16.45.68 1.31 2.69.94 0 .67.01 1.3.01 1.49 0 .21-.15.45-.55.38A7.995 7.995 0 0 1 0 8c0-4.42 3.58-8 8-8Z" />
    </svg>
  )
}

function GithubRepoPicker({
  hostId,
  account,
  whose,
  value,
  onChange,
}: {
  hostId: string
  account: string | null
  whose: string
  value: RepoChoice | null
  onChange: (repo: RepoChoice) => void
}) {
  const source = `${hostId}\n${account ?? ""}`
  const [input, setInput] = useState("")
  const q = input.trim()
  const { active, setActive, listRef } = useListActive(q)

  const listed = useAtomValue(query("profiles.githubRepos", hostId, { account }))
  const read = resultValue(listed)
  const [good, setGood] = useState<{ source: string; list: GithubRepoList } | null>(null)
  if (read && !read.error && (good?.source !== source || good.list !== read)) setGood({ source, list: read })
  const kept = good?.source === source ? good.list : undefined
  const shown = read && !(read.error && kept) ? read : kept
  const listFailed = resultError(listed)
  const list = shown ? { list: shown, err: undefined } : listFailed ? { list: undefined, err: listFailed } : null

  const [asked, setAsked] = useState("")
  useEffect(() => (q ? after(400, () => setAsked(q)) : undefined), [q])
  const searched = useAtomValue(asked ? query("profiles.githubRepos", hostId, { account, q: asked }) : noSearch)
  const found = resultValue(searched)
  const searchFailed = resultError(searched)
  const search = !q || asked !== q ? null : searchFailed ? { list: undefined, err: searchFailed } : found ? { list: found, err: undefined } : null

  const repos = q ? mergeRepos(filterRepos(list?.list?.repos ?? [], q), search?.list?.repos ?? []) : (list?.list?.repos ?? [])
  const typed = repoFromInput(q)
  const options: (GithubRepo | RepoChoice)[] = [
    ...(typed && !repos.some((r) => r.full_name.toLowerCase() === typed.toLowerCase()) ? [{ full_name: typed, name: typed.split("/")[1] ?? typed }] : []),
    ...repos,
  ]
  const listError = list?.err ?? list?.list?.error
  const searchError = search?.err ?? search?.list?.error

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && options.length) {
      e.preventDefault()
      setActive((a) => (e.key === "ArrowDown" ? (a + 1) % options.length : a <= 0 ? options.length - 1 : a - 1))
    } else if (e.key === "Enter" && (active >= 0 || options.length === 1)) {
      e.preventDefault()
      const chosen = options[Math.max(active, 0)]
      if (chosen) onChange(chosen)
    }
  }

  const status =
    list && !listError && !q
      ? `As ${list.list?.account ?? account ?? "?"} (${whose}): the repositories it owns, collaborates on or contributed to, most recently pushed first. Typing searches its organizations' too.`
      : q && searchError && !listError
        ? `Searching its organizations failed: ${searchError}`
        : q && search && !options.length
          ? "Nothing found. Type OWNER/REPO, or paste a GitHub URL, to clone any repository."
          : ""

  return (
    <div className="space-y-2">
      <Input
        value={input}
        onChange={(e) => setInput(e.target.value)}
        onKeyDown={onKeyDown}
        placeholder="Search, or OWNER/REPO"
        aria-label="Search repositories"
        autoFocus
        autoComplete="off"
        spellCheck={false}
      />
      <div ref={listRef} role="listbox" aria-label="Repositories" className="h-56 overflow-y-auto rounded-md border border-line bg-bg/60">
        {options.map((r, i) => {
          const repo = "private" in r ? r : null
          const [owner] = r.full_name.split("/")
          const picked = value?.full_name.toLowerCase() === r.full_name.toLowerCase()
          return (
            <button
              type="button"
              key={r.full_name}
              role="option"
              aria-selected={picked}
              data-repo={r.full_name}
              data-active={i === active}
              data-index={i}
              onClick={() => onChange(r)}
              title={repo?.description ?? r.full_name}
              className={clsx(
                "flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12.5px] hover:bg-white/[0.04]",
                i === active && "bg-white/[0.07]",
                picked && "bg-accent/10",
              )}
            >
              {picked ? (
                <Check size={13} className="shrink-0 text-accent" />
              ) : repo?.private ? (
                <Lock size={13} className="shrink-0 text-faint" />
              ) : (
                <GithubMark size={13} className="text-faint" />
              )}
              <span className="min-w-0 flex-1 truncate">
                {!repo && <span className="text-muted">Clone </span>}
                <span className="text-muted">{owner}/</span>
                <span className="text-fg">{r.name}</span>
                {repo?.description && <span className="ml-2 text-faint">{repo.description}</span>}
              </span>
              {repo?.fork && (
                <span title="A fork" className="shrink-0 text-faint">
                  <GitFork size={12} />
                </span>
              )}
              {repo?.archived && (
                <span title="Archived" className="shrink-0 text-faint">
                  <Archive size={12} />
                </span>
              )}
              {repo?.pushed_at && <span className="w-16 shrink-0 text-right text-[11px] text-faint">{timeAgo(repo.pushed_at)}</span>}
            </button>
          )
        })}
        {(!list || (q && !search)) && (
          <div className="flex items-center gap-2 px-3 py-1.5 text-[12px] text-faint">
            <Loader2 size={12} className="animate-spin" /> {list ? "Searching its organizations…" : "Asking gh for the repositories…"}
          </div>
        )}
        {listError && <div className="p-3 text-[12px] text-red-400">gh couldn't list the repositories: {listError}</div>}
      </div>
      {status && <div className="text-[11.5px] text-faint">{status}</div>}
    </div>
  )
}

function DirPicker({ hostId, value, onChange }: { hostId: string; value: string; onChange: (v: string) => void }) {
  const { active, setActive, listRef } = useListActive(value)
  const slash = value.lastIndexOf("/")
  const dir = value.slice(0, slash + 1)
  const prefix = value.slice(slash + 1)
  const change = useEffectEvent(onChange)
  const typedAfter = useEffectEvent((d: string) => value.slice(d.length))

  const home = useAtomValue(query("host.listDirs", hostId, {}))
  const homePath = resultValue(home)?.path
  const startedOn = useRef<string | null>(null)
  useEffect(() => {
    if (homePath === undefined || startedOn.current === hostId) return
    startedOn.current = hostId
    change(withSlash(homePath))
  }, [homePath, hostId])

  const [asked, setAsked] = useState(dir)
  useEffect(() => (dir ? after(120, () => setAsked(dir)) : undefined), [dir])
  const result = useAtomValue(asked ? query("host.listDirs", hostId, { path: asked }) : noListing)
  const failed = resultError(result)
  const read = failed === null ? resultValue(result) : undefined
  const expanded = read && asked.startsWith("~") ? withSlash(read.path) : null
  useEffect(() => {
    if (expanded !== null && asked === dir) change(expanded + typedAfter(asked))
  }, [expanded, asked, dir])

  const [loaded, setLoaded] = useState<{ dir: string; listing: DirListing | undefined; err: string | null } | null>(null)
  const readDir = expanded ?? asked
  if (asked && (read || failed) && (loaded === null || loaded.dir !== readDir || loaded.listing !== read || loaded.err !== failed))
    setLoaded({ dir: readDir, listing: read, err: failed })
  const homeFailed = resultError(home)
  const current = dir === "" ? (homeFailed === null ? null : { listing: undefined, err: homeFailed }) : loaded?.dir === dir ? loaded : null
  const listing = current?.listing
  const lower = prefix.toLowerCase()
  const matches = (listing?.entries ?? []).filter((e) => (!e.hidden || prefix.startsWith(".")) && e.name.toLowerCase().startsWith(lower))
  const exact = listing?.entries.find((e) => e.name === prefix)

  const pick = (e: DirListing["entries"][number] | string) => onChange(withSlash(typeof e === "string" ? e : e.path))
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && matches.length) {
      e.preventDefault()
      setActive((a) => (e.key === "ArrowDown" ? (a + 1) % matches.length : a <= 0 ? matches.length - 1 : a - 1))
    } else if (e.key === "Tab" && !e.shiftKey && (active >= 0 || (prefix && matches.length))) {
      e.preventDefault()
      const chosen = active >= 0 ? matches[active] : matches.length === 1 ? matches[0] : undefined
      if (chosen) pick(chosen)
      else {
        const common = commonPrefix(matches.map((m) => m.name))
        if (common.length >= prefix.length) onChange(dir + common)
      }
    } else if (e.key === "Enter") {
      e.preventDefault()
      const chosen = active >= 0 ? matches[active] : exact
      if (chosen) pick(chosen)
    }
  }

  let status: string | null = null
  if (listing && prefix !== "." && prefix !== "..") {
    const target = prefix ? exact : !listing.exists ? undefined : listing
    status = target
      ? target.is_git
        ? "✓ Git repository. Tasks can use worktrees."
        : "Not a git repository. Worktrees are disabled."
      : matches.length
        ? "Tab to complete, or keep typing to name a new folder."
        : "New folder. It's created when you add the project."
  }

  return (
    <div className="space-y-2">
      <Input
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={onKeyDown}
        placeholder="/path/to/repo"
        className="font-mono text-[12px]"
        autoFocus
        autoComplete="off"
        spellCheck={false}
      />
      <div ref={listRef} className="h-56 overflow-y-auto rounded-md border border-line bg-bg/60">
        {listing?.parent && !prefix && (
          <button
            type="button"
            onClick={() => listing.parent && pick(listing.parent)}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12.5px] text-muted hover:bg-white/[0.04]"
          >
            <ArrowUp size={13} /> ..
          </button>
        )}
        {matches.map((e, i) => (
          <button
            type="button"
            key={e.path}
            data-active={i === active}
            data-index={i}
            onClick={() => pick(e)}
            className={clsx("flex w-full items-center gap-2 px-3 py-1.5 text-left text-[12.5px] hover:bg-white/[0.04]", i === active && "bg-white/[0.07]")}
          >
            {e.is_git ? <FolderGit2 size={13} className="text-accent" /> : <Folder size={13} className="text-faint" />}
            <span className={e.is_git ? "text-fg" : "text-muted"}>{e.name}</span>
          </button>
        ))}
        {current?.err && <div className="p-3 text-[12px] text-red-400">{current.err}</div>}
        {value && !dir && <div className="p-3 text-[12px] text-faint">Enter an absolute path, or start with ~/</div>}
      </div>
      {status && <div className="text-[11.5px] text-faint">{status}</div>}
    </div>
  )
}

export function NewProjectModal({ profile, onClose }: { profile?: string | undefined; onClose: () => void }) {
  const [names] = useState(() => profileNames(board.get().profiles))
  const [profileName, setProfileName] = useState(profile !== undefined && names.includes(profile) ? profile : (names[0] ?? ""))
  const [host, setHost] = useState(() => defaultAgentHost() ?? board.get().localHostId ?? "")
  const hostCount = useBoard((s) => s.hosts.filter((h) => holdsProjects(h, s.hostSettings[h.id]?.role)).length)
  const profileRow = useBoard((s) => s.profiles.find((p) => p.host_id === host && p.name === profileName))
  const profileId = profileRow?.id
  const hostConfigs = useBoard(useShallow((s) => s.claudeConfigs.filter((c) => c.host_id === host)))
  const pickConfigs = hostConfigs.length > 0
  const [configIds, setConfigIds] = useState<ReadonlyArray<string>>([])
  const pickedConfigs = configIds.filter((id) => hostConfigs.some((c) => c.id === id))
  const [configDir, setConfigDir] = useState("~/.claude")
  const ready = profileId !== undefined || (profileName.trim() !== "" && (pickConfigs ? pickedConfigs.length > 0 : configDir.trim() !== ""))
  const [name, setName] = useState("")
  const [path, setPath] = useState("")
  const [key, setKey] = useState("")
  const [source, setSource] = useState(loadProjectSource)
  const fromGithub = source === "github"
  const [repo, setRepo] = useState<RepoChoice | null>(null)
  const cloneDir = profileRow?.clone_dir?.trim() || defaultCloneDir(profileName)
  const [dest, setDest] = useState<string | null>(null)
  const clonePathNow = repo ? (dest ?? clonePath(cloneDir, repo.name)) : ""
  const [createRepo, setCreateRepo] = useState(false)
  const [repoName, setRepoName] = useState("")
  const [owner, setOwner] = useState("")
  const [visibility, setVisibility] = useState<"private" | "public">("private")
  const creating = !fromGithub && createRepo
  const folderName = lastPart(path) ?? ""
  const [pushFailed, setPushFailed] = useState<{ projectId: string; repo: string; path: string; error: string } | null>(null)
  const [{ busy, error }, run] = useAction()
  const [hidden, setHidden] = useState(false)
  const err = hidden ? null : error
  const closed = useRef(false)
  useEffect(() => {
    closed.current = false
    return () => {
      closed.current = true
    }
  }, [])

  const pickSource = (s: ProjectSource) => {
    setSource(s)
    saveProjectSource(s)
    setHidden(true)
  }

  const submit = (): void => {
    if (!ready || busy) return
    setHidden(false)
    const key_ = key || undefined
    const add = Effect.gen(function* () {
      let pid = profileId
      if (pid === undefined) {
        const ids = pickConfigs
          ? pickedConfigs.map((id) => AgentConfigId.make(id))
          : [(yield* mutate("configs.create", host, { config: { name: profileName, config_dir: configDir.trim() } })).id]
        pid = (yield* mutate("profiles.create", host, { profile: { name: profileName, claude_config_ids: ids } })).id
      }
      if (fromGithub && repo) {
        const clone = { profile_id: pid, repo: repo.full_name, repo_path: clonePathNow.trim(), name, key: key_ }
        return { project: yield* mutate("projects.clone", host, { clone }), github: undefined }
      }
      if (creating) {
        return yield* mutate("projects.createOnGithub", host, {
          project: {
            profile_id: pid,
            repo_path: path,
            visibility,
            repo_name: repoName.trim() || undefined,
            owner: owner.trim() || undefined,
            name,
            key: key_,
          },
        })
      }
      return { project: yield* mutate("projects.create", host, { project: { profile_id: pid, name, repo_path: path, key: key_ } }), github: undefined }
    })
    void run(Effect.forkDetach(add, { startImmediately: true }).pipe(Effect.flatMap(Fiber.join))).then((exit) => {
      if (closed.current || !Exit.isSuccess(exit)) return
      const { project: p, github } = exit.value
      if (github?.push_error) {
        setPushFailed({ projectId: p.id, repo: github.full_name, path: p.repo_path, error: github.push_error })
        return
      }
      onClose()
      navigate({ name: "board", projectId: p.id })
    })
  }

  if (pushFailed) {
    return (
      <Modal title="Project added, but not pushed" onClose={onClose} width="max-w-xl">
        <div className="space-y-4 text-[13px]">
          <p>
            Created <span className="font-mono">{pushFailed.repo}</span> on GitHub and added the project, but its commits weren't pushed:
          </p>
          <div role="alert" className="rounded-md border border-red-500/40 bg-red-500/10 p-2 text-xs text-red-300">
            {pushFailed.error}
          </div>
          <p className="text-muted">
            The repository on GitHub is empty. Once that's sorted out, push it from <span className="font-mono">{pushFailed.path}</span> with{" "}
            <span className="font-mono">git push -u origin HEAD</span>.
          </p>
          <ModalFooter>
            <div className="flex justify-end">
              <Button
                variant="primary"
                onClick={() => {
                  onClose()
                  navigate({ name: "board", projectId: pushFailed.projectId })
                }}
              >
                Open project
              </Button>
            </div>
          </ModalFooter>
        </div>
      </Modal>
    )
  }

  const submitLabel = fromGithub
    ? busy
      ? "Cloning…"
      : "Clone and add project"
    : creating
      ? busy
        ? "Creating…"
        : `Create ${visibility} repository and add project`
      : "Add project"

  return (
    <Modal title="Add project" onClose={onClose} width="max-w-xl">
      <div className="space-y-4">
        <div className="flex w-fit items-center gap-0.5 rounded-lg border border-line bg-panel p-0.5" role="radiogroup" aria-label="Add it from">
          {(
            [
              ["folder", "Folder", <Folder key="f" size={12} />, "A folder on the host: a repository, or a new folder"],
              ["github", "GitHub", <GithubMark key="g" size={12} />, "Clone one of the GitHub repositories gh can reach on the host"],
            ] as const
          ).map(([id, label, icon, hint]) => (
            <button
              key={id}
              type="button"
              role="radio"
              aria-checked={source === id}
              title={hint}
              onClick={() => pickSource(id)}
              className={clsx("flex items-center gap-1.5 rounded-md px-2.5 py-1 text-[12px]", source === id ? "bg-raised text-fg" : "text-muted hover:text-fg")}
            >
              {icon} {label}
            </button>
          ))}
        </div>
        {hostCount > 1 && (
          <Field label="Host" hint="The machine the repository is on. Its agents run there.">
            <HostSelect
              projects
              value={host}
              onChange={(h) => {
                setHost(h)
                setConfigIds([])
                setPath("")
                setRepo(null)
                setDest(null)
                setHidden(true)
              }}
            />
          </Field>
        )}
        {names.length > 1 && (
          <SelectField
            label="Profile"
            hint="The Claude profile the project's agents run under."
            value={profileName}
            onChange={setProfileName}
            options={names.map((n) => [n, n])}
          />
        )}
        {fromGithub ? (
          <>
            <Field label="Repository">
              <GithubRepoPicker
                hostId={host}
                account={profileRow?.github_account || null}
                whose={profileRow?.github_account ? `${profileName}'s GitHub account` : "gh's active account"}
                value={repo}
                onChange={(r) => {
                  setRepo(r)
                  setDest(null)
                  setHidden(true)
                }}
              />
            </Field>
            {repo && (
              <TextField
                label={`Clone ${repo.full_name} into`}
                hint={
                  <>
                    A new folder, or an empty one. A clone of it that's there already is added as it is. {profileName}'s repositories go in{" "}
                    <span className="font-mono">{cloneDir}</span> (Settings → Profiles).
                  </>
                }
                className="font-mono text-[12px]"
                value={clonePathNow}
                onValue={setDest}
                spellCheck={false}
              />
            )}
          </>
        ) : (
          <>
            <Field label="Repository folder">
              <DirPicker hostId={host} value={path} onChange={setPath} />
            </Field>
            <div className="space-y-3 rounded-lg border border-line bg-panel/50 p-3">
              <label className="flex items-center gap-2 text-[13px]">
                <input type="checkbox" checked={createRepo} onChange={(e) => setCreateRepo(e.target.checked)} />
                Create a GitHub repository for it
              </label>
              {creating && (
                <>
                  <div className="flex w-fit items-center gap-0.5 rounded-lg border border-line bg-panel p-0.5" role="radiogroup" aria-label="Visibility">
                    {(["private", "public"] as const).map((v) => (
                      <button
                        key={v}
                        type="button"
                        role="radio"
                        aria-checked={visibility === v}
                        onClick={() => setVisibility(v)}
                        className={clsx(
                          "flex items-center gap-1.5 rounded-md px-2.5 py-1 text-[12px]",
                          visibility === v ? "bg-raised text-fg" : "text-muted hover:text-fg",
                        )}
                      >
                        {v === "private" ? <Lock size={12} /> : <Globe size={12} />} {v === "private" ? "Private" : "Public"}
                      </button>
                    ))}
                  </div>
                  <div className="grid grid-cols-2 gap-3">
                    <TextField
                      label="Owner"
                      hint="An organization, or leave empty for the profile's GitHub account."
                      value={owner}
                      placeholder={profileRow?.github_account?.split("/").pop() || "your account"}
                      onValue={setOwner}
                      spellCheck={false}
                    />
                    <TextField label="Repository name" value={repoName} placeholder={folderName || "name"} onValue={setRepoName} spellCheck={false} />
                  </div>
                </>
              )}
            </div>
          </>
        )}
        {!profileId &&
          (pickConfigs ? (
            <Field label={`Configs for "${profileName}" on this host`} hint="This host has no such profile yet; it's created with these configs.">
              <ConfigPicker hostId={host} value={configIds} onChange={setConfigIds} />
            </Field>
          ) : (
            <TextField
              label={`Claude config directory for "${profileName}" on this host`}
              hint="This host has no such profile yet; it's created with this directory."
              value={configDir}
              onValue={setConfigDir}
              className="font-mono text-[12px]"
              spellCheck={false}
            />
          ))}
        <div className="grid grid-cols-[1fr_120px] gap-3">
          <TextField label="Name" value={name} placeholder={lastPart(fromGithub ? clonePathNow : path) ?? "Project"} onValue={setName} />
          <TextField label="Key" value={key} placeholder="auto" onValue={(v) => setKey(v.toUpperCase())} maxLength={6} />
        </div>
        <SaveFooter
          error={err}
          onCancel={onClose}
          submitLabel={submitLabel}
          busy={busy}
          spin={fromGithub || creating}
          disabled={busy || !ready || (fromGithub ? !repo || !clonePathNow.trim() : !path || (creating && !(repoName.trim() || folderName)))}
          onSubmit={submit}
          className="space-y-4"
        />
      </div>
    </Modal>
  )
}
