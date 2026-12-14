import { useAtomValue } from "@effect/atom-react"
import { backgroundIdle, heldTodos, type HostTask, mutate, query, STATUSES, taskAtom, unreadInReview } from "@huntaway/client"
import { TaskId, type Todo } from "@huntaway/contracts"
import { AsyncResult } from "effect/reactivity"
import { Stack, useLocalSearchParams } from "expo-router"
import { useEffect, useState } from "react"
import { Text, View } from "react-native"
import { Composer } from "../../../components/composer"
import { Markdown } from "../../../components/markdown"
import { PluginFrame } from "../../../components/pluginFrame"
import { ThreadView } from "../../../components/thread"
import { ConfirmSheet, Empty, ErrorText, Icon, IconButton, KeyboardView, Pill, s, Section, Sheet, SheetRow } from "../../../components/ui"
import { agentNote, statusLabel } from "../../../logic/board"
import { connectionAtom, openInBrowser, param } from "../../../state/board"
import { moveTask, runExit, useAction } from "../../../state/core"
import { AGENT_COLOR, colors, space, STATUS_COLOR, tint } from "../../../theme"

const prLabel = (url: string): string => {
  const n = /\/pull\/(\d+)/.exec(url)?.[1]
  return n === undefined ? "Pull request" : `PR #${n}`
}

const TODO_ICON = { pending: "ellipse-outline", in_progress: "ellipsis-horizontal-circle", completed: "checkmark-circle" } as const
const TODO_COLOR = { pending: colors.faint, in_progress: colors.blue, completed: colors.green } as const

const Todos = ({ todos }: { readonly todos: ReadonlyArray<Todo> }) => (
  <View style={{ gap: 6 }}>
    {todos.map((todo, i) => (
      <View key={`${i}:${todo.text}`} style={[s.row, { alignItems: "flex-start" }]}>
        <Icon name={TODO_ICON[todo.status]} size={17} color={TODO_COLOR[todo.status]} />
        <Text style={[s.body, s.flex1, todo.status === "completed" && { color: colors.muted, textDecorationLine: "line-through" }]}>{todo.text}</Text>
      </View>
    ))}
  </View>
)

function PluginSection(p: { readonly host: string; readonly plugin: string; readonly name: string; readonly taskId: string; readonly onLeave: () => void }) {
  const [empty, setEmpty] = useState(true)
  return (
    <View>
      {!empty && <Section title={p.name} />}
      <PluginFrame host={p.host} page={{ plugin: p.plugin, path: "", search: "" }} slot="task" taskId={p.taskId} onEmpty={setEmpty} onLeave={p.onLeave} />
    </View>
  )
}

function Details(p: { readonly host: string; readonly task: HostTask; readonly onClose: () => void }) {
  const plugins = useAtomValue(query("plugins.list", p.host, undefined))
  const shown = AsyncResult.isSuccess(plugins) ? plugins.value.filter((pl) => pl.task && pl.error === null) : []
  return (
    <Sheet title="Details" onClose={p.onClose}>
      <View style={{ paddingHorizontal: space.sm, gap: space.sm }}>
        {p.task.description.trim() === "" ? <Text style={s.faint}>No description.</Text> : <Markdown text={p.task.description} onLeave={p.onClose} />}
        {p.task.branch !== null && (
          <View style={s.row}>
            <Icon name="git-branch-outline" size={15} />
            <Text style={[s.muted, s.flex1, { fontFamily: "monospace", fontSize: 13 }]} selectable>
              {p.task.branch}
            </Text>
          </View>
        )}
      </View>
      {p.task.todos.length > 0 && (
        <>
          <Section title="Todos" count={p.task.todos.length} />
          <View style={{ paddingHorizontal: space.sm }}>
            <Todos todos={p.task.todos} />
          </View>
        </>
      )}
      {shown.map((pl) => (
        <PluginSection key={pl.id} host={p.host} plugin={pl.id} name={pl.name} taskId={p.task.id} onLeave={p.onClose} />
      ))}
    </Sheet>
  )
}

export default function TaskScreen() {
  const params = useLocalSearchParams()
  const host = param(params["host"])
  const id = param(params["id"])
  const task = useAtomValue(taskAtom({ host_id: host, id }))
  const connection = useAtomValue(connectionAtom)
  const [{ busy, error }, run] = useAction()
  const [open, setOpen] = useState<"actions" | "move" | "details" | null>(null)
  const [moveError, setMoveError] = useState<string | null>(null)
  const [held, setHeld] = useState<{ readonly status: HostTask["status"]; readonly items: ReadonlyArray<Todo> } | null>(null)
  const fresh = task !== undefined && unreadInReview(task)
  useEffect(() => {
    if (fresh) runExit(mutate("tasks.update", host, { id: TaskId.make(id), patch: { review_unread: false } }), () => undefined)
  }, [fresh, host, id])
  if (task === undefined)
    return (
      <View style={s.screen}>
        <Stack.Screen options={{ title: "" }} />
        <Empty title="Loading the task…" />
      </View>
    )
  const agent = agentNote(task)
  const checks = task.pr_checks?.outcome
  const done = task.todos.filter((t) => t.status === "completed").length
  const prUrl = task.pr_url
  return (
    <KeyboardView offset={90}>
      <Stack.Screen
        options={{ title: task.key, headerRight: () => <IconButton icon="ellipsis-horizontal" label="More" onPress={() => setOpen("actions")} /> }}
      />
      <View style={{ paddingHorizontal: space.lg, paddingBottom: space.md, gap: space.sm, borderBottomWidth: 1, borderBottomColor: colors.line }}>
        <Text style={[s.title, { fontSize: 18, lineHeight: 24 }]} numberOfLines={3}>
          {task.title}
        </Text>
        <View style={[s.wrap, { gap: 6, alignItems: "center" }]}>
          <Pill
            label={statusLabel(task.status)}
            color={STATUS_COLOR[task.status]}
            accessibilityLabel={`Status: ${statusLabel(task.status)}. Move`}
            onPress={() => setOpen("move")}
          />
          {agent && <Pill label={agent.label} color={AGENT_COLOR[agent.state]} busy={agent.state === "working"} icon="time-outline" />}
          {prUrl && (
            <Pill
              label={prLabel(prUrl)}
              color={checks === "failed" ? colors.red : checks === "passed" ? colors.green : colors.accent}
              icon={checks === "failed" ? "close-circle-outline" : checks === "passed" ? "checkmark-circle-outline" : "git-pull-request-outline"}
              role="link"
              onPress={() => openInBrowser(prUrl)}
            />
          )}
          {task.todos.length > 0 && (
            <Pill
              label={`${done}/${task.todos.length}`}
              color={colors.muted}
              icon="checkbox-outline"
              accessibilityLabel={`Todos: ${done} of ${task.todos.length} done`}
              onPress={() => setOpen("details")}
            />
          )}
        </View>
        {task.status === "needs_attention" && task.attention_reason !== null && (
          <View style={[s.row, { alignItems: "flex-start", padding: space.sm, borderRadius: 8, backgroundColor: tint(colors.amber, 0.1) }]}>
            <Icon name="alert-circle" size={16} color={colors.amber} />
            <Text style={[s.muted, s.flex1, { color: colors.amber }]}>{task.attention_reason}</Text>
          </View>
        )}
        {error && <ErrorText>{error}</ErrorText>}
        {moveError && <ErrorText>{moveError}</ErrorText>}
      </View>
      <View style={s.flex1}>
        <ThreadView host={host} task={task} />
      </View>
      <Composer
        host={host}
        taskId={id}
        running={task.running}
        queued={task.queued_message}
        queueable={task.running && task.steerable && !backgroundIdle(task)}
        inset
      />
      {open === "actions" && (
        <Sheet title={task.key} onClose={() => setOpen(null)}>
          <SheetRow
            icon={task.running ? "stop-circle-outline" : "play-circle-outline"}
            label={task.running ? "Stop the agent" : "Start the agent"}
            danger={task.running}
            disabled={busy}
            onPress={() => {
              setOpen(null)
              if (task.running) run(mutate("tasks.stop", host, { id: TaskId.make(id) }))
              else run(mutate("tasks.send", host, { id: TaskId.make(id), text: "" }))
            }}
          />
          <SheetRow icon="swap-horizontal-outline" label="Move to…" detail={statusLabel(task.status)} onPress={() => setOpen("move")} />
          <SheetRow icon="information-circle-outline" label="Details" detail="Description, todos, documents" onPress={() => setOpen("details")} />
          {prUrl && (
            <SheetRow
              icon="git-pull-request-outline"
              label="Open the pull request"
              detail={prUrl.replace(/^https:\/\/github\.com\//, "")}
              onPress={() => openInBrowser(prUrl)}
            />
          )}
          {connection._tag === "board" && (
            <SheetRow icon="open-outline" label="Open on the web" onPress={() => openInBrowser(`${connection.link.url}/t/${id}`)} />
          )}
        </Sheet>
      )}
      {open === "move" && (
        <Sheet title="Move to" onClose={() => setOpen(null)}>
          {STATUSES.map((st) => (
            <SheetRow
              key={st.id}
              dot={STATUS_COLOR[st.id]}
              label={st.label}
              selected={st.id === task.status}
              onPress={() => {
                setOpen(null)
                if (st.id === task.status) return
                setMoveError(null)
                const items = heldTodos(task, st.id)
                if (items.length > 0) return setHeld({ status: st.id, items })
                moveTask({ host_id: host, id: task.id }, { status: st.id }, setMoveError)
              }}
            />
          ))}
        </Sheet>
      )}
      {held && (
        <ConfirmSheet
          title="The todo list isn't complete"
          confirm="Move anyway"
          onClose={() => setHeld(null)}
          onConfirm={() => {
            setHeld(null)
            moveTask({ host_id: host, id: task.id }, { status: held.status, todos_override: true }, setMoveError)
          }}
        >
          <View style={{ paddingHorizontal: space.sm, gap: space.sm }}>
            <Text style={s.muted}>
              {task.key} stays In progress until its agent&apos;s todo list is complete. {held.items.length === 1 ? "This item isn't" : "These items aren't"}{" "}
              done:
            </Text>
            <Todos todos={held.items} />
            <Text style={s.muted}>Its agent can finish them, or you can move it to {statusLabel(held.status)} anyway.</Text>
          </View>
        </ConfirmSheet>
      )}
      {open === "details" && <Details host={host} task={task} onClose={() => setOpen(null)} />}
    </KeyboardView>
  )
}
