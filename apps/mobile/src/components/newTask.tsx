import { type HostProject, mutate } from "@huntaway/client"
import { ProjectId } from "@huntaway/contracts"
import { Exit } from "effect"
import { useState } from "react"
import { ScrollView, Switch, Text, View } from "react-native"
import { openTask } from "../state/board"
import { useAction } from "../state/core"
import { useDictation } from "../state/dictation"
import { colors, space } from "../theme"
import { Button, Chip, ErrorText, Input, MicButton, s, Sheet } from "./ui"

export function NewTask(p: { readonly projects: ReadonlyArray<HostProject>; readonly initial: HostProject | undefined; readonly onClose: () => void }) {
  const [project, setProject] = useState<HostProject | undefined>(p.initial ?? (p.projects.length === 1 ? p.projects[0] : undefined))
  const [title, setTitle] = useState("")
  const [description, setDescription] = useState("")
  const [start, setStart] = useState(true)
  const [{ busy, error }, run] = useAction()
  const dictation = useDictation(setDescription)
  const create = () => {
    if (!project) return
    dictation.drop()
    const host = project.host_id
    run(
      mutate("tasks.create", host, {
        task: {
          project_id: ProjectId.make(project.id),
          ...(title.trim() ? { title: title.trim() } : {}),
          description: description.trim(),
          status: start ? "in_progress" : "todo",
          ...(start ? { start: true } : {}),
        },
      }),
      (exit) => {
        if (Exit.isFailure(exit)) return
        p.onClose()
        openTask(host, exit.value.id)
      },
    )
  }
  return (
    <Sheet
      title="New task"
      onClose={p.onClose}
      footer={
        <View style={{ gap: space.sm }}>
          {error && <ErrorText>{error}</ErrorText>}
          <Button
            title={start ? "Create and start" : "Create"}
            kind="primary"
            icon={start ? "play" : "add"}
            busy={busy}
            disabled={!project || (!title.trim() && !description.trim())}
            onPress={create}
          />
        </View>
      }
    >
      <View style={{ paddingHorizontal: space.sm, gap: space.md }}>
        {p.projects.length > 1 && (
          <View style={{ gap: 6 }}>
            <Text style={s.label}>Project</Text>
            <ScrollView horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" contentContainerStyle={{ gap: space.sm }}>
              {p.projects.map((proj) => (
                <Chip
                  key={`${proj.host_id}/${proj.id}`}
                  label={proj.name}
                  selected={proj.host_id === project?.host_id && proj.id === project.id}
                  onPress={() => setProject(proj)}
                />
              ))}
            </ScrollView>
          </View>
        )}
        <View>
          <Input
            style={[{ minHeight: 120, textAlignVertical: "top", paddingTop: 12 }, dictation.available && { paddingBottom: 52 }]}
            value={description}
            onChangeText={(t) => {
              dictation.edited(t)
              setDescription(t)
            }}
            placeholder={dictation.phase === "listening" ? "Listening…" : "What should the agent do?"}
            accessibilityLabel="What should the agent do?"
            multiline
            autoFocus
          />
          <MicButton dictation={dictation} text={description} size={40} style={{ position: "absolute", right: 8, bottom: 8 }} />
        </View>
        {dictation.error && <ErrorText>{dictation.error}</ErrorText>}
        <Input value={title} onChangeText={setTitle} placeholder="Title (optional: the board writes one)" accessibilityLabel="Title" />
        <View style={[s.row, s.between]}>
          <Text style={s.body}>Start its agent now</Text>
          <Switch
            value={start}
            onValueChange={setStart}
            trackColor={{ true: colors.accentStrong, false: colors.line }}
            accessibilityLabel="Start its agent now"
          />
        </View>
      </View>
    </Sheet>
  )
}
