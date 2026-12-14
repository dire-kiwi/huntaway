import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import { DesktopCheck, DesktopFrameResult, DesktopStatus, TaskDesktop } from "../desktop.ts"
import { Conflict, Forbidden, NotFound, Unavailable } from "../errors.ts"
import { TerminalTool } from "../host.ts"
import { ProfileId, TaskId } from "../ids.ts"
import { PluginFailed, PluginId, PluginInfo, PluginPage, PluginPageRequest } from "../plugin.ts"
import { NullStr, OptBool, OptInt, OptNullStr, OptStr } from "../schema.ts"
import { Auth } from "../session.ts"
import { NewSignIn, NewSpace, SignedIn, SignIn, SignInChange, Space, SpacesStatus, SpaceView } from "../space.ts"
import { SpeechStatus, SpeechTranscript } from "../speech.ts"
import { BringResult, BringSignIns, BrowserSource, TeleportImport, TeleportSites } from "../teleport.ts"
import { adminRpc, ErrIU, ErrNCU, ErrNI, ErrNIU, ErrNU, opRpc, readRpc, termRpc } from "./helpers.ts"

const Ticket = Schema.Struct({ ticket: Schema.String })

export const TerminalStatus = Schema.Struct({
  available: Schema.Boolean,
  running: Schema.Boolean,
  cwd: NullStr,
  reason: NullStr,
  tool: Schema.NullOr(TerminalTool),
})
export interface TerminalStatus extends Schema.Schema.Type<typeof TerminalStatus> {}

export const TerminalClientFrame = Schema.Union([
  Schema.Struct({ type: Schema.Literal("resize"), cols: Schema.Int, rows: Schema.Int }),
  Schema.Struct({ type: Schema.Literal("ack"), bytes: Schema.Int }),
  Schema.Struct({ type: Schema.Literal("pong") }),
])
export type TerminalClientFrame = typeof TerminalClientFrame.Type

const TermRef = { task_id: TaskId, tool: OptNullStr }

export class TerminalRpcs extends RpcGroup.make(
  termRpc("terminal.status", { payload: TermRef, success: TerminalStatus, error: NotFound }),
  termRpc("terminal.open", { payload: TermRef, success: Ticket, error: ErrNU }),
  termRpc("terminal.kill", { payload: TermRef, error: NotFound }),
  termRpc("terminal.keepalive", { payload: { task_id: TaskId, tool: Schema.String }, error: NotFound }),
).middleware(Auth) {}

export const BrowserRole = Schema.Literals(["view", "desktop"])
export type BrowserRole = typeof BrowserRole.Type

export const BrowserPage = Schema.Struct({ url: Schema.String, title: Schema.String, loading: Schema.Boolean })
export type BrowserPage = typeof BrowserPage.Type

export const BrowserServerFrame = Schema.Union([
  Schema.Struct({ type: Schema.Literal("page"), url: Schema.String, title: Schema.String, loading: Schema.Boolean }),
  Schema.Struct({ type: Schema.Literal("viewport"), width: Schema.Int, height: Schema.Int }),
  Schema.Struct({ type: Schema.Literal("installing"), phase: Schema.String, received: Schema.Finite, total: Schema.Finite }),
  Schema.Struct({ type: Schema.Literal("desktop") }),
  Schema.Struct({ type: Schema.Literal("error"), message: Schema.String }),
])
export type BrowserServerFrame = typeof BrowserServerFrame.Type

export const BrowserClientFrame = Schema.Union([
  Schema.Struct({ type: Schema.Literal("ack") }),
  Schema.Struct({ type: Schema.Literal("resize"), width: Schema.Int, height: Schema.Int }),
  Schema.Struct({
    type: Schema.Literal("mouse"),
    action: Schema.Literals(["down", "up", "move"]),
    x: Schema.Finite,
    y: Schema.Finite,
    button: Schema.Literals(["none", "left", "middle", "right"]),
    buttons: Schema.Int,
    clickCount: Schema.Int,
    modifiers: Schema.Int,
  }),
  Schema.Struct({ type: Schema.Literal("wheel"), x: Schema.Finite, y: Schema.Finite, dx: Schema.Finite, dy: Schema.Finite, modifiers: Schema.Int }),
  Schema.Struct({
    type: Schema.Literal("key"),
    action: Schema.Literals(["down", "up"]),
    key: Schema.String,
    code: Schema.String,
    keyCode: Schema.Int,
    text: OptStr,
    modifiers: Schema.Int,
  }),
  Schema.Struct({ type: Schema.Literal("text"), text: Schema.String }),
  Schema.Struct({ type: Schema.Literal("navigate"), url: Schema.String }),
  Schema.Struct({ type: Schema.Literal("go"), go: Schema.Literals(["back", "forward", "reload", "stop"]) }),
])
export type BrowserClientFrame = typeof BrowserClientFrame.Type

export class BrowserRpcs extends RpcGroup.make(
  opRpc("browser.open", { payload: { task_id: TaskId, width: OptInt, height: OptInt, url: OptStr }, success: Ticket, error: NotFound }),
  termRpc("browser.pane", { payload: { task_id: TaskId }, success: Ticket, error: NotFound }),
  readRpc("browser.status", { payload: { task_id: TaskId }, success: Schema.NullOr(BrowserPage), error: NotFound }),
).middleware(Auth) {}

export class DesktopRpcs extends RpcGroup.make(
  termRpc("desktop.status", { success: DesktopStatus }),
  adminRpc("desktop.setEnabled", { payload: { enabled: Schema.Boolean }, success: DesktopStatus }),
  adminRpc("desktop.install", { success: DesktopStatus, error: Unavailable }),
  adminRpc("desktop.uninstall", { success: DesktopStatus, error: Conflict }),
  adminRpc("desktop.stop", { success: DesktopStatus }),
  adminRpc("desktop.check", { success: DesktopCheck }),
  termRpc("desktop.frame", {
    payload: { task_id: Schema.optional(TaskId), pid: OptInt, window_id: OptInt, if_none_match: OptStr },
    success: DesktopFrameResult,
  }),
  termRpc("desktop.ops", { payload: { task_id: TaskId }, success: TaskDesktop, error: NotFound }),
).middleware(Auth) {}

const SpaceRef = { id: Schema.String }

export class SpacesRpcs extends RpcGroup.make(
  termRpc("spaces.status", { success: SpacesStatus }),
  adminRpc("spaces.create", { payload: NewSpace, success: Space, error: ErrNIU }),
  adminRpc("spaces.start", { payload: SpaceRef, success: Space, error: ErrNU }),
  adminRpc("spaces.stop", { payload: SpaceRef, success: Space, error: ErrNU }),
  adminRpc("spaces.delete", { payload: SpaceRef, error: ErrNU }),
  adminRpc("spaces.syncAgents", { payload: SpaceRef, success: Space, error: ErrNU }),
  adminRpc("spaces.setAgentTools", { payload: { enabled: Schema.Boolean }, success: SpacesStatus }),
  termRpc("spaces.view", { payload: { id: Schema.String, interactive: OptBool }, success: SpaceView, error: ErrNU }),
  adminRpc("signIns.list", { payload: { profile_id: Schema.optional(ProfileId) }, success: Schema.Array(SignIn) }),
  adminRpc("signIns.create", { payload: NewSignIn, success: SignIn, error: ErrNI }),
  adminRpc("signIns.update", { payload: SignInChange, success: SignIn, error: ErrNI }),
  adminRpc("signIns.delete", { payload: SpaceRef, error: NotFound }),
  adminRpc("spaces.signIn", { payload: { id: Schema.String, sign_in_id: Schema.String }, success: SignedIn, error: ErrNIU }),
).middleware(Auth) {}

export class TeleportRpcs extends RpcGroup.make(
  termRpc("teleport.sources", { success: Schema.Array(BrowserSource), error: Unavailable }),
  termRpc("teleport.sites", { payload: { browser: Schema.String, profile: Schema.String }, success: TeleportSites, error: ErrNIU }),
  adminRpc("teleport.bring", { payload: BringSignIns, success: BringResult, error: ErrNIU }),
  termRpc("teleport.imports", { payload: SpaceRef, success: Schema.Array(TeleportImport) }),
  adminRpc("teleport.remove", { payload: { import_id: Schema.String }, error: ErrNU }),
).middleware(Auth) {}

export class SpeechRpcs extends RpcGroup.make(
  readRpc("speech.status", { success: SpeechStatus }),
  adminRpc("speech.download", { payload: { model: Schema.String }, success: SpeechStatus, error: ErrNCU }),
  adminRpc("speech.cancel", { success: SpeechStatus }),
  adminRpc("speech.remove", { payload: { model: Schema.String }, success: SpeechStatus, error: NotFound }),
  adminRpc("speech.select", { payload: { model: Schema.String }, success: SpeechStatus, error: NotFound }),
  opRpc("speech.transcribe", { payload: { audio: Schema.String }, success: SpeechTranscript, error: ErrIU }),
).middleware(Auth) {}

export class PluginRpcs extends RpcGroup.make(
  readRpc("plugins.list", { success: Schema.Array(PluginInfo) }),
  readRpc("plugins.page", { payload: PluginPageRequest, success: PluginPage, error: Schema.Union([NotFound, PluginFailed]) }),
  readRpc("plugins.call", {
    payload: { plugin: PluginId, method: Schema.String, payload: Schema.Unknown },
    success: Schema.Unknown,
    error: Schema.Union([NotFound, Forbidden, PluginFailed]),
  }),
).middleware(Auth) {}
