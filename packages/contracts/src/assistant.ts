import { Schema } from "effect"
import { NullNum, NullStr, OptKeyBool, OptKeyStr, StrArr } from "./schema.ts"

export const MemoryFileKind = Schema.Literals(["user", "memory", "log", "other"])
export type MemoryFileKind = typeof MemoryFileKind.Type

export const MemoryFileInfo = Schema.Struct({ path: Schema.String, kind: MemoryFileKind, size: Schema.Finite, chars: NullNum, modified: NullStr })
export type MemoryFileInfo = typeof MemoryFileInfo.Type

export const MemoryOverview = Schema.Struct({
  task_id: Schema.String,
  dir: Schema.String,
  cap: Schema.Finite,
  cap_bytes: Schema.Finite,
  today: Schema.String,
  history: Schema.Boolean,
  files: Schema.Array(MemoryFileInfo),
  import_prompt: Schema.String,
})
export type MemoryOverview = typeof MemoryOverview.Type

export const MemoryFileContent = Schema.Struct({ path: Schema.String, content: Schema.String, rev: NullStr })
export type MemoryFileContent = typeof MemoryFileContent.Type

export const MemoryWrite = Schema.Struct({ path: Schema.String, content: Schema.String, commit: NullStr })
export type MemoryWrite = typeof MemoryWrite.Type

export const MemoryCommit = Schema.Struct({ sha: Schema.String, author: Schema.String, date: Schema.String, message: Schema.String, files: StrArr })
export type MemoryCommit = typeof MemoryCommit.Type

export const MemoryHistory = Schema.Struct({ commits: Schema.Array(MemoryCommit) })

export const MemoryDiff = Schema.Struct({ rev: Schema.String, diff: Schema.String })
export type MemoryDiff = typeof MemoryDiff.Type

export const GoogleFile = Schema.Struct({ path: Schema.String, exists: Schema.Boolean, private: Schema.Boolean })
export type GoogleFile = typeof GoogleFile.Type

export const GoogleAccount = Schema.Struct({
  email: Schema.String,
  file: Schema.String,
  refresh_token: Schema.Boolean,
  private: Schema.Boolean,
  scopes: StrArr,
  missing_scopes: StrArr,
})
export type GoogleAccount = typeof GoogleAccount.Type

export const GoogleServer = Schema.Struct({
  id: Schema.String,
  enabled: Schema.Boolean,
  on: Schema.Boolean,
  command: Schema.String,
  command_found: Schema.Boolean,
})
export type GoogleServer = typeof GoogleServer.Type

export const GoogleStatus = Schema.Struct({
  connected: Schema.Boolean,
  account: NullStr,
  problem: NullStr,
  warnings: StrArr,
  server: Schema.NullOr(GoogleServer),
  client_secret: GoogleFile,
  credentials_dir: Schema.String,
  accounts: Schema.Array(GoogleAccount),
  consent_command: Schema.String,
  host: Schema.String,
  consent_port: Schema.Finite,
  verified: OptKeyBool,
  verify_error: OptKeyStr,
})
export type GoogleStatus = typeof GoogleStatus.Type

export const ConnectionState = Schema.Struct({ connected: Schema.Boolean, account: NullStr, problem: NullStr })
export type ConnectionState = typeof ConnectionState.Type

export const BriefRating = Schema.Literals(["up", "down", "clear"])
export type BriefRating = typeof BriefRating.Type

export const BriefKind = Schema.Literals(["calendar", "mail", "drive", "board", "other"])
export type BriefKind = typeof BriefKind.Type

export const BriefItem = Schema.Struct({ kind: BriefKind, topic: Schema.String, title: Schema.String })
export type BriefItem = typeof BriefItem.Type

export const BriefFeedback = Schema.Struct({ line: NullStr, content: Schema.String, commit: NullStr })
export type BriefFeedback = typeof BriefFeedback.Type

export const SuggestionAction = Schema.Literals(["done", "wont_fix", "merge", "remind", "backlog", "start", "message", "delete"])
export type SuggestionAction = typeof SuggestionAction.Type

export const SuggestionChoice = Schema.Union([SuggestionAction, Schema.Literal("keep")])
export type SuggestionChoice = typeof SuggestionChoice.Type

export const SuggestionOutcome = Schema.Struct({ choice: SuggestionChoice, at: Schema.String, remind_at: OptKeyStr })
export type SuggestionOutcome = typeof SuggestionOutcome.Type

export const TaskSuggestion = Schema.Struct({
  task_id: Schema.String,
  key: Schema.String,
  title: Schema.String,
  reason: Schema.String,
  actions: Schema.Array(SuggestionAction),
  remind_at: NullStr,
  message: NullStr,
  outcome: Schema.NullOr(SuggestionOutcome),
})
export type TaskSuggestion = typeof TaskSuggestion.Type

export const SUGGESTIONS_CODE = "task_suggestions"

export const TaskSuggestions = Schema.Struct({ title: Schema.String, suggestions: Schema.Array(TaskSuggestion) })
export type TaskSuggestions = typeof TaskSuggestions.Type
