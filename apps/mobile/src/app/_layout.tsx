import { RegistryContext, useAtom, useAtomValue } from "@effect/atom-react"
import { router, Stack } from "expo-router"
import { StatusBar } from "expo-status-bar"
import { ActivityIndicator, Pressable, Text, View } from "react-native"
import { SafeAreaProvider, useSafeAreaInsets } from "react-native-safe-area-context"
import { ConfirmSheet, Icon, s } from "../components/ui"
import { askedLinkAtom, connectionAtom, openInBrowser, startConnection, startProfile, useBoard } from "../state/board"
import { registry } from "../state/core"
import { colors, radius, space, tint } from "../theme"

startConnection()
startProfile()

function ConnectionBanner() {
  const insets = useSafeAreaInsets()
  const connected = useBoard((b) => b.connected)
  const authed = useBoard((b) => b.authed)
  const loaded = useBoard((b) => b.loaded)
  const connection = useAtomValue(connectionAtom)
  if (connection._tag !== "board" || (authed !== false && (connected || !loaded))) return null
  const refused = authed === false
  const color = refused ? colors.red : colors.amber
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={refused ? "The board turned this phone down" : "Reconnecting to the board"}
      onPress={() => router.navigate("/board")}
      style={[
        s.row,
        s.box,
        {
          position: "absolute",
          alignSelf: "center",
          bottom: insets.bottom + 68,
          paddingHorizontal: space.md,
          height: 36,
          borderRadius: radius.pill,
          backgroundColor: colors.raised,
          borderColor: tint(color, 0.5),
        },
      ]}
    >
      {refused ? <Icon name="lock-closed" size={14} color={color} /> : <ActivityIndicator size="small" color={color} />}
      <Text style={{ color: colors.fg, fontSize: 13, fontWeight: "600" }}>{refused ? "The board turned this phone down" : "Reconnecting to the board…"}</Text>
    </Pressable>
  )
}

function LinkPrompt() {
  const [url, setUrl] = useAtom(askedLinkAtom)
  if (url === null) return null
  return (
    <ConfirmSheet
      title="Open this link?"
      confirm="Open in the browser"
      icon="open-outline"
      onClose={() => setUrl(null)}
      onConfirm={() => {
        setUrl(null)
        openInBrowser(url)
      }}
    >
      <View style={{ paddingHorizontal: space.sm, gap: space.sm }}>
        <Text style={s.muted}>It leaves the app, and goes to:</Text>
        <Text style={[s.body, { color: colors.accent }]} selectable>
          {url}
        </Text>
      </View>
    </ConfirmSheet>
  )
}

export default function RootLayout() {
  return (
    <RegistryContext.Provider value={registry}>
      <SafeAreaProvider>
        <StatusBar style="light" />
        <View style={s.screen}>
          <Stack
            screenOptions={{
              headerStyle: { backgroundColor: colors.bg },
              headerShadowVisible: false,
              headerTintColor: colors.fg,
              headerBackButtonDisplayMode: "minimal",
              contentStyle: { backgroundColor: colors.bg },
            }}
          >
            <Stack.Screen name="(tabs)" options={{ headerShown: false }} />
            <Stack.Screen name="connect" options={{ title: "Connect a board" }} />
            <Stack.Screen name="task/[host]/[id]" options={{ title: "" }} />
            <Stack.Screen name="page" options={{ title: "" }} />
          </Stack>
          <ConnectionBanner />
          <LinkPrompt />
        </View>
      </SafeAreaProvider>
    </RegistryContext.Provider>
  )
}
