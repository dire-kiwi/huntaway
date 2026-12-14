import { useAtomValue } from "@effect/atom-react"
import { Redirect, Tabs } from "expo-router"
import { useState } from "react"
import { ActivityIndicator, type ColorValue, Text, View } from "react-native"
import { Icon, type IconName, s, Sheet, SheetRow, Tap } from "../../components/ui"
import { connectionAtom, inboxCountAtom, pickProfile, profileNames, useBoard, useProfile } from "../../state/board"
import { colors, radius, space } from "../../theme"

const icon = (name: IconName, active: IconName) =>
  function TabIcon({ color, focused }: { color: ColorValue; focused: boolean }) {
    return <Icon name={focused ? active : name} size={23} color={typeof color === "string" ? color : colors.faint} />
  }

function ProfileButton() {
  const names = useBoard(profileNames)
  const profile = useProfile()
  const [open, setOpen] = useState(false)
  if (names.length < 2 || profile === null) return null
  return (
    <>
      <Tap
        label={`Profile ${profile}`}
        hitSlop={8}
        onPress={() => setOpen(true)}
        style={[s.row, { gap: 4, height: 32, paddingHorizontal: space.md, marginRight: space.md, borderRadius: radius.pill, backgroundColor: colors.raised }]}
      >
        <Icon name="person-circle-outline" size={16} color={colors.muted} />
        <Text style={{ color: colors.fg, fontSize: 14, fontWeight: "600", maxWidth: 120 }} numberOfLines={1}>
          {profile}
        </Text>
        <Icon name="chevron-down" size={12} color={colors.faint} />
      </Tap>
      {open && (
        <Sheet title="Profile" onClose={() => setOpen(false)}>
          {names.map((name) => (
            <SheetRow
              key={name}
              icon="person-circle-outline"
              label={name}
              selected={name === profile}
              onPress={() => {
                pickProfile(name)
                setOpen(false)
              }}
            />
          ))}
        </Sheet>
      )}
    </>
  )
}

const profile = () => <ProfileButton />

export default function TabsLayout() {
  const connection = useAtomValue(connectionAtom)
  const waiting = useAtomValue(inboxCountAtom)
  if (connection._tag === "loading")
    return (
      <View style={[s.screen, s.center]}>
        <ActivityIndicator color={colors.accent} />
      </View>
    )
  if (connection._tag === "none") return <Redirect href="/connect" />
  return (
    <Tabs
      screenOptions={{
        headerStyle: { backgroundColor: colors.bg },
        headerShadowVisible: false,
        headerTintColor: colors.fg,
        headerTitleAlign: "left",
        headerTitleStyle: { fontSize: 22, fontWeight: "700" },
        tabBarStyle: { backgroundColor: colors.panel, borderTopColor: colors.line },
        tabBarActiveTintColor: colors.fg,
        tabBarInactiveTintColor: colors.faint,
        tabBarLabelStyle: { fontSize: 11, fontWeight: "600" },
        tabBarBadgeStyle: { backgroundColor: colors.amber, color: colors.bg, fontSize: 11, fontWeight: "700" },
        sceneStyle: { backgroundColor: colors.bg },
      }}
    >
      <Tabs.Screen
        name="index"
        options={{
          title: "Inbox",
          tabBarIcon: icon("file-tray-outline", "file-tray"),
          ...(waiting > 0 ? { tabBarBadge: waiting > 99 ? "99+" : waiting } : {}),
        }}
      />
      <Tabs.Screen name="tasks" options={{ title: "Tasks", tabBarIcon: icon("list-outline", "list"), headerRight: profile }} />
      <Tabs.Screen
        name="assistant"
        options={{ title: "Assistant", tabBarIcon: icon("sparkles-outline", "sparkles"), tabBarHideOnKeyboard: true, headerRight: profile }}
      />
      <Tabs.Screen name="docs" options={{ title: "Docs", tabBarIcon: icon("document-text-outline", "document-text"), headerRight: profile }} />
      <Tabs.Screen name="board" options={{ title: "Board", tabBarIcon: icon("hardware-chip-outline", "hardware-chip") }} />
    </Tabs>
  )
}
