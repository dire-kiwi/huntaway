package nz.huntaway.rune

import android.Manifest
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.widget.FrameLayout
import dev.rune.RuneActivity

/** Rune's activity, with web views over its surface and the phone's speech recognition. */
class MainActivity : RuneActivity() {
    private lateinit var pages: Pages
    private lateinit var speech: Speech
    private var density = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary(nativeLibraryName())
        Bridge.start()
        density = resources.configuration.densityDpi
        Bridge.event("phone.name", 0, Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL)
        super.onCreate(savedInstanceState)
        pages = Pages(findViewById<FrameLayout>(android.R.id.content)) { runeView.requestFocus() }
        speech = Speech(this)
        Bridge.attach(this)
        // The app outlives its activity: whatever pages it had open went with the last one.
        Bridge.event("web.reset", 0, "")
        speech.introduce()
    }

    fun command(what: String, id: Long, text: String) {
        when (what) {
            "web.load" -> pages.load(id, text)
            "web.title" -> pages.title(id, text)
            "web.show" -> pages.show(id, text)
            "web.hide" -> pages.show(null, "")
            "web.run" -> pages.run(id, text)
            "web.close" -> pages.close(id)
            "dictation.ask" -> askForMicrophone()
            "dictation.start" -> speech.start(text, onDevice = id != 0L)
            "dictation.stop" -> speech.stop()
            "dictation.abort" -> speech.end()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (newConfig.densityDpi == density) return
        density = newConfig.densityDpi
        // Rune reads the density only when its surface changes, and a new display size leaves that as big as it was.
        if (runeView.holder.surface.isValid) {
            runeView.surfaceChanged(runeView.holder, PixelFormat.OPAQUE, runeView.width, runeView.height)
        }
        runeView.requestApplyInsets()
    }

    private fun askForMicrophone() {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            Bridge.event("dictation.granted", 1, "")
        } else {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), MICROPHONE)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (requestCode == MICROPHONE) {
            val granted = grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED
            Bridge.event("dictation.granted", if (granted) 1 else 0, "")
        } else {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        }
    }

    override fun onStop() {
        speech.end()
        super.onStop()
    }

    override fun onDestroy() {
        Bridge.detach(this)
        speech.end()
        pages.closeAll()
        super.onDestroy()
    }

    private companion object {
        // Rune's own codes start at 0x5255.
        const val MICROPHONE = 0x4857
    }
}
