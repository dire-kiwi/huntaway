package nz.huntaway.rune

import android.os.Handler
import android.os.Looper

/**
 * The one way between the app's Rust and what Rune has no part for (crates/platform): a named command with a number and
 * a text each way.
 */
object Bridge {
    private val main = Handler(Looper.getMainLooper())
    private var activity: MainActivity? = null

    /** Tells Rust where to send commands. */
    @JvmStatic
    external fun start()

    /** Tells Rust that something happened. From any thread. */
    @JvmStatic
    external fun event(what: String, id: Long, text: String)

    /** Called by Rust in the middle of a frame, so what it asks is done right after, in the order asked. */
    @JvmStatic
    fun command(what: String, id: Long, text: String) {
        main.post { activity?.command(what, id, text) }
    }

    fun attach(to: MainActivity) {
        activity = to
    }

    fun detach(from: MainActivity) {
        if (activity === from) activity = null
    }
}
