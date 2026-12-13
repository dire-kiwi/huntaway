export type Json = Record<string, unknown>

export interface FakeAccount {
  host: string
  login: string
  token: string
  active?: boolean | undefined
}

export interface FakeCheck {
  name: string
  state: string
  bucket: string
  workflow?: string | undefined
  link?: string | undefined
  startedAt?: string | undefined
  completedAt?: string | undefined
  id?: number | undefined
  conclusion?: string | undefined
  required?: boolean | undefined
  kind?: "check" | "status" | undefined
  suite?: { readonly id: number; readonly status: string } | undefined
}

export interface FakeRemark {
  author: string
  authorAssociation?: string | undefined
  id?: string | undefined
  bot?: boolean | undefined
  url?: string | undefined
}

export interface FakeComment extends FakeRemark {
  body: string
  createdAt?: string | undefined
}

export interface FakeReview extends FakeRemark {
  state: string
  body?: string | undefined
  submittedAt?: string | undefined
}

export interface FakeThreadComment extends FakeComment {
  line?: number | null | undefined
}

export interface FakeThread {
  path: string
  comments: ReadonlyArray<FakeThreadComment>
}

export interface FakePull {
  number: number
  title: string
  body: string
  state: string
  isDraft?: boolean | undefined
  head: string
  base: string
  headOid?: string | undefined
  author?: string | undefined
  mergeable?: string | undefined
  mergeStateStatus?: string | undefined
  reviewDecision?: string | undefined
  isCrossRepository?: boolean | undefined
  checks?: ReadonlyArray<FakeCheck> | undefined
  comments?: ReadonlyArray<FakeComment> | undefined
  reviews?: ReadonlyArray<FakeReview> | undefined
  diff?: string | undefined
  stack?: number | null | undefined
  merged_at?: string | null | undefined
  mergeMethod?: string | undefined
  autoMerge?: boolean | undefined
  deletedBranch?: boolean | undefined
  mergeAsync?: "merged" | "pending" | "failed" | undefined
  mergeAsyncPending?: boolean | undefined
  reviewThreads?: ReadonlyArray<FakeThread> | undefined
  threadsPage?: number | undefined
  unreadable?: string | undefined
  mergeableState?: string | undefined
  rebasedTo?: string | undefined
}

export interface FakeIssue {
  number: number
  title: string
  body: string
  state: string
  author?: string | undefined
  labels?: ReadonlyArray<string> | undefined
  comments?: ReadonlyArray<FakeComment> | undefined
}

export interface FakeRun {
  databaseId: number
  workflowName?: string | undefined
  displayTitle?: string | undefined
  headBranch?: string | undefined
  event?: string | undefined
  status?: string | undefined
  conclusion?: string | undefined
  url?: string | undefined
  createdAt?: string | undefined
  log?: string | undefined
}

export interface FakeRepo {
  default_branch?: string | undefined
  description?: string | null | undefined
  private?: boolean | undefined
  fork?: boolean | undefined
  archived?: boolean | undefined
  pushed_at?: string | null | undefined
  collaborators?: ReadonlyArray<string> | undefined
  contributors?: ReadonlyArray<string> | undefined
  source?: string | undefined
  cloneFails?: string | undefined
  cloneBreaks?: "checkout" | "after" | undefined
  created?: boolean | undefined
  pushed?: boolean | undefined
  pulls?: ReadonlyArray<FakePull> | undefined
  issues?: ReadonlyArray<FakeIssue> | undefined
  runs?: ReadonlyArray<FakeRun> | undefined
  stacks?: Readonly<Record<string, ReadonlyArray<number>>> | undefined
  jobs?: Readonly<Record<string, string>> | undefined
}

export interface FakeRoute {
  stdout?: string | undefined
  stderr?: string | undefined
  code?: number | undefined
  json?: unknown
}

export interface FakeGhCall {
  args: ReadonlyArray<string>
  cwd: string
  as: string | null
  host: string | null
  repo: string | null
  envToken: boolean
  configDir: string | null
  configModes: ReadonlyArray<string> | null
  dbus: string | null
}

export interface FakeGitHubState {
  accounts?: ReadonlyArray<FakeAccount> | undefined
  orgs?: Readonly<Record<string, ReadonlyArray<string>>> | undefined
  gitProtocol?: Readonly<Record<string, string>> | undefined
  createFails?: string | undefined
  pushFails?: string | undefined
  defaultRepo?: string | null | undefined
  repos?: Readonly<Record<string, FakeRepo>> | undefined
  help?: Readonly<Record<string, string>> | undefined
  routes?: Readonly<Record<string, FakeRoute>> | undefined
  calls?: ReadonlyArray<FakeGhCall> | undefined
}
