import { Status } from "@huntaway/contracts"
import { Schema } from "effect"
import { Atom } from "effect/reactivity"
import { stored, storedBare } from "./storage"

const Keys = Schema.Array(Schema.String)
const OpenClosed = Schema.Literals(["open", "closed"])
const Flag = Schema.Literals(["0", "1"])

export const boardViewAtom = storedBare("ia.boardView", Schema.Literals(["board", "list", "triage", "graph"]), "board")
export const boardSortAtom = storedBare("ia.board.sort", Schema.String, null)
export const backlogAtom = storedBare("ia.board.backlog", OpenClosed, "closed")
export const archivedSectionAtom = storedBare("ia.board.archived", OpenClosed, "closed")
export const boardColumnAtom = Atom.family((board: string) => storedBare(`ia.board.column.${board}`, Status, null))
export const stacksAtom = storedBare("ia.board.stacks", Schema.Literals(["gathered", "spread"]), "gathered")
export const stackViewsAtom = stored("ia.board.stackViews", Schema.Record(Schema.String, Schema.Boolean), {})
export const collapsedSectionsAtom = stored("ia.sidebar.collapsedSections", Keys, [])
export const collapsedGroupsAtom = stored("ia.collapsedGroups", Keys, [])
export const hiddenProjectsAtom = stored("ia.hiddenProjects", Keys, [])
export const pinnedProjectsAtom = stored("ia.pinnedProjects", Keys, [])
export const favoriteProjectsAtom = stored("ia.favoriteProjects", Keys, [])
export const usageOpenAtom = storedBare("ia.usageOpen", Flag, "1")
export const penTabAtom = Atom.family((profile: string) => storedBare(`ia.pen.${profile}`, Schema.String, null))
export const penCollapsedAtom = Atom.family((profile: string) => stored(`ia.pen.collapsed.${profile}`, Keys, []))
export const browserShareAtom = storedBare("ia.browserShare", Schema.String, null)
export const browserUrlAtom = Atom.family((key: string) => storedBare(`ia.browser:${key}`, Schema.String, null))
export const codeIgnoredAtom = storedBare("ia.code.ignored", Flag, "0")

export const LayoutMode = Schema.Literals(["kanban", "threads"])
export type LayoutMode = typeof LayoutMode.Type
export const layoutModeAtom = storedBare("ia.layoutMode", LayoutMode, "kanban")

export const InboxSort = Schema.Literals(["priority", "recent"])
export type InboxSort = typeof InboxSort.Type
export const inboxSortAtom = storedBare("ia.inbox.sort", InboxSort, "priority")

export const inboxOpenSectionsAtom = stored("ia.inbox.openSections", Keys, ["pinned", "inbox"])
export const inboxProjectAtom = Atom.family((profile: string) => storedBare(`ia.inbox.project.${profile}`, Schema.String, null))
