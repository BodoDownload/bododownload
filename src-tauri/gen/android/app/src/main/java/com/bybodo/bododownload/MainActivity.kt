package com.bybodo.bododownload

import android.content.Intent
import android.os.BadParcelableException
import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.net.URI
import java.net.URISyntaxException
import java.util.concurrent.atomic.AtomicReference

class MainActivity : TauriActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        if (savedInstanceState == null) receiveSharedLink(intent)
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)

        // Wry attaches its WebView inside this container. Resize the WebView itself so its
        // viewport stays clear even when this Android WebView does not expose CSS safe areas.
        val content = checkNotNull(findViewById<View>(android.R.id.content))
        val protectedInsets = WindowInsetsCompat.Type.systemBars() or
            WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime()
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            // A combined mask takes the largest inset on each edge. The keyboard and
            // navigation bar can overlap, so adding their heights would shrink twice.
            val occupied = insets.getInsets(protectedInsets)
            view.setPadding(occupied.left, occupied.top, occupied.right, occupied.bottom)
            WindowInsetsCompat.CONSUMED
        }
        ViewCompat.requestApplyInsets(content)
    }

    override fun onNewIntent(intent: Intent) {
        receiveSharedLink(intent)
        super.onNewIntent(intent)
    }

    private fun receiveSharedLink(intent: Intent?) {
        if (intent?.action != Intent.ACTION_SEND || intent.type != "text/plain" ||
            (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0
        ) return

        val text = try {
            intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.also {
                intent.removeExtra(Intent.EXTRA_TEXT)
            }
        } catch (_: BadParcelableException) {
            null
        } ?: return
        if (text.length > MAX_SHARED_TEXT_LENGTH) return

        val candidate = sharedUrl.findAll(text).singleOrNull()?.value ?: return
        val uri = try {
            URI(candidate)
        } catch (_: URISyntaxException) {
            return
        }
        val authority = uri.rawAuthority ?: return
        if (authority.isEmpty() || '@' in authority) return

        pendingSharedLink.set(candidate.substringBefore('#'))
    }

    companion object {
        private const val MAX_SHARED_TEXT_LENGTH = 32 * 1024
        private val sharedUrl = Regex("""(?U)(?<!\S)https?://\S+""", RegexOption.IGNORE_CASE)
        private val pendingSharedLink = AtomicReference<String?>()

        internal fun takeSharedLink(): String? = pendingSharedLink.getAndSet(null)
    }
}
