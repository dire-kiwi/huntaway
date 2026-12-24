package nz.huntaway.rune

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import java.io.IOException
import java.util.Locale
import kotlin.concurrent.thread

/**
 * The phone's speech recognition. It says what happens as `dictation.*` events and always ends with `dictation.ended`;
 * what they mean for a text field is Rust's (crates/platform/src/dictation.rs).
 */
class Speech(private val context: Context) {
    private var recognizer: SpeechRecognizer? = null
    private var microphone: Microphone? = null
    private var stopping = false

    fun introduce() {
        val available = SpeechRecognizer.isRecognitionAvailable(context)
        val onDevice = Build.VERSION.SDK_INT >= 33 && SpeechRecognizer.isOnDeviceRecognitionAvailable(context)
        val can = (if (available || onDevice) 1L else 0L) or (if (onDevice) 2L else 0L)
        Bridge.event("dictation.phone", can, Locale.getDefault().toLanguageTag())
    }

    fun start(language: String, onDevice: Boolean) {
        release()
        stopping = false
        try {
            val made =
                if (onDevice && Build.VERSION.SDK_INT >= 33) {
                    SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
                } else {
                    SpeechRecognizer.createSpeechRecognizer(context)
                }
            recognizer = made
            made.setRecognitionListener(Listener(made))
            made.startListening(ask(language, onDevice))
        } catch (e: Exception) {
            // A maker's own recogniser can throw anything here; the person is told and can type.
            Bridge.event("dictation.error", 0, "audio-capture\n${e.message.orEmpty()}")
            release()
            Bridge.event("dictation.ended", 0, "")
        }
    }

    private fun ask(language: String, onDevice: Boolean): Intent =
        Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, language)
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
            if (onDevice) putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
            if (Build.VERSION.SDK_INT >= 33) {
                // A recogniser stops at the first pause unless the sound comes from us: then it goes on until we stop.
                val sound = Microphone().also { microphone = it }
                putExtra(RecognizerIntent.EXTRA_ENABLE_FORMATTING, RecognizerIntent.FORMATTING_OPTIMIZE_QUALITY)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, sound.heard)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
                putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, Microphone.RATE)
                putExtra(RecognizerIntent.EXTRA_SEGMENTED_SESSION, RecognizerIntent.EXTRA_AUDIO_SOURCE)
                sound.start()
            }
        }

    /** Asks for what was heard last; the recogniser ends once it has said it. */
    fun stop() {
        stopping = true
        microphone?.stop()
        recognizer?.stopListening()
    }

    fun end() {
        if (release()) Bridge.event("dictation.ended", 0, "")
    }

    private fun release(): Boolean {
        microphone?.close()
        microphone = null
        val was = recognizer ?: return false
        recognizer = null
        try {
            was.cancel()
            was.destroy()
        } catch (_: IllegalArgumentException) {
            // Android unbinds a service it never bound, when the recogniser was gone already.
        }
        return true
    }

    private inner class Listener(private val of: SpeechRecognizer) : RecognitionListener {
        private val current get() = recognizer === of

        override fun onReadyForSpeech(params: Bundle?) {
            if (current) Bridge.event("dictation.started", 0, "")
        }

        override fun onPartialResults(results: Bundle?) = say(results, done = false)

        override fun onResults(results: Bundle?) {
            say(results, done = true)
            if (current) end()
        }

        override fun onSegmentResults(results: Bundle) {
            say(results, done = true)
            if (current && stopping) end()
        }

        override fun onEndOfSegmentedSession() {
            if (current) end()
        }

        override fun onError(error: Int) {
            if (!current) return
            Bridge.event("dictation.error", 0, code(error) + "\n")
            end()
        }

        private fun say(results: Bundle?, done: Boolean) {
            val text = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: return
            if (current && (done || text.isNotEmpty())) Bridge.event("dictation.heard", if (done) 1 else 0, text)
        }

        override fun onBeginningOfSpeech() = Unit

        override fun onRmsChanged(rmsdB: Float) = Unit

        override fun onBufferReceived(buffer: ByteArray?) = Unit

        override fun onEndOfSpeech() = Unit

        override fun onEvent(eventType: Int, params: Bundle?) = Unit
    }

    private fun code(error: Int): String =
        when (error) {
            SpeechRecognizer.ERROR_AUDIO -> "audio-capture"
            SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "service-not-allowed"
            SpeechRecognizer.ERROR_NETWORK,
            SpeechRecognizer.ERROR_NETWORK_TIMEOUT,
            SpeechRecognizer.ERROR_SERVER,
            SpeechRecognizer.ERROR_SERVER_DISCONNECTED,
            -> "network"
            SpeechRecognizer.ERROR_NO_MATCH -> "no-speech"
            SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE, SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED -> "language-not-supported"
            SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> "speech-timeout"
            SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> "busy"
            SpeechRecognizer.ERROR_TOO_MANY_REQUESTS -> "too-many-requests"
            else -> "unknown"
        }
}

/** The microphone's sound as a stream a recogniser reads, until [stop]. */
private class Microphone {
    private val pipe = ParcelFileDescriptor.createPipe()
    val heard: ParcelFileDescriptor = pipe[0]

    @Volatile private var on = true

    @SuppressLint("MissingPermission") // Rust asks for it before it starts a dictation.
    fun start() {
        val least = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val size = least.coerceAtLeast(RATE / 5)
        val source = MediaRecorder.AudioSource.VOICE_RECOGNITION
        val record = AudioRecord(source, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, size)
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            pipe[1].close()
            throw IOException("the microphone didn't open")
        }
        record.startRecording()
        thread(name = "dictation") {
            val sound = ByteArray(size)
            try {
                ParcelFileDescriptor.AutoCloseOutputStream(pipe[1]).use { out ->
                    while (on) {
                        val read = record.read(sound, 0, sound.size)
                        if (read < 0) break
                        out.write(sound, 0, read)
                    }
                }
            } catch (_: IOException) {
                // The recogniser stopped reading.
            } finally {
                record.release()
            }
        }
    }

    /** The stream ends, and what is in it can still be read. */
    fun stop() {
        on = false
    }

    fun close() {
        stop()
        heard.close()
    }

    companion object {
        const val RATE = 16_000
    }
}
