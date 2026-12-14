import { Schema } from "effect"

export class NotFound extends Schema.TaggedError<NotFound, { readonly brand: unique symbol }>()("NotFound", { what: Schema.String, id: Schema.String }) {}
export class Invalid extends Schema.TaggedError<Invalid, { readonly brand: unique symbol }>()("Invalid", { field: Schema.String, reason: Schema.String }) {}

export const ConflictReason = Schema.Literals([
  "agent_running",
  "worktree_made",
  "merging",
  "todos_unfinished",
  "pr_not_approved",
  "changed_meanwhile",
  "has_session",
  "archived",
  "already_running",
  "not_pending",
  "moved_on",
  "duplicate_name",
  "restart_in_progress",
  "in_use",
  "worktree_kept",
  "git_refused",
  "whole_repository",
  "pr_not_open",
  "nothing_failed",
  "nothing_to_choose",
  "stack_not_ready",
  "not_connected",
  "no_task",
  "nothing_to_send",
  "no_profile",
])
export type ConflictReason = typeof ConflictReason.Type

export class Conflict extends Schema.TaggedError<Conflict, { readonly brand: unique symbol }>()("Conflict", {
  reason: ConflictReason,
  detail: Schema.String,
}) {}
export class Forbidden extends Schema.TaggedError<Forbidden, { readonly brand: unique symbol }>()("Forbidden", { scope: Schema.String }) {}
export class Unauthorized extends Schema.TaggedError<Unauthorized, { readonly brand: unique symbol }>()("Unauthorized", {}) {}
export class HostOffline extends Schema.TaggedError<HostOffline, { readonly brand: unique symbol }>()("HostOffline", {
  host_id: Schema.String,
  host_name: Schema.String,
}) {}
export class HostRefused extends Schema.TaggedError<HostRefused, { readonly brand: unique symbol }>()("HostRefused", {
  host_id: Schema.String,
  reason: Schema.String,
}) {}
export class Unavailable extends Schema.TaggedError<Unavailable, { readonly brand: unique symbol }>()("Unavailable", {
  what: Schema.String,
  reason: Schema.String,
}) {}
export class External extends Schema.TaggedError<External, { readonly brand: unique symbol }>()("External", {
  service: Schema.String,
  reason: Schema.String,
}) {}
