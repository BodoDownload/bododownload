package com.bybodo.bododownload

import android.app.Activity
import android.content.Intent
import android.os.Build
import android.os.BadParcelableException
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import java.net.URI
import java.net.URISyntaxException
import java.util.concurrent.atomic.AtomicReference

class MainActivity : TauriActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        if (savedInstanceState == null) receiveSharedLink(intent)
        // At the main screen Back leaves BodoDownload the way Home does. Finishing the
        // activity would end the app and stop every download. Tauri's back handler runs first
        // while the app has a layer to close, but only in the first activity: after a swipe
        // from Recents the app reopens in a new one, so ask the page to close its top layer.
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                val webView = findWebView(window.decorView)
                if (webView == null) {
                    moveTaskToBack(true)
                    return
                }
                webView.evaluateJavascript("Boolean(window.bodoBack && window.bodoBack())") {
                    if (it != "true") moveTaskToBack(true)
                }
            }
        })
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
        current = this
        systemBars?.let { applySystemBars(this, it) }
    }

    private fun findWebView(view: View): WebView? {
        if (view is WebView) return view
        if (view !is ViewGroup) return null
        for (index in 0 until view.childCount) findWebView(view.getChildAt(index))?.let { return it }
        return null
    }

    override fun onDestroy() {
        if (current === this) current = null
        super.onDestroy()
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

        val candidate = sharedUrl.findAll(text).singleOrNull()?.groupValues?.get(1) ?: return
        val uri = try {
            URI(candidate)
        } catch (_: URISyntaxException) {
            return
        }
        val authority = uri.rawAuthority ?: return
        if (authority.isEmpty() || '@' in authority) return

        pendingSharedLink.set(candidate.substringBefore('#'))
    }

    class SystemBars(val color: Int, val dark: Boolean)

    companion object {
        // The activity on screen, and the theme's bar colours, so a reopened window gets them too.
        @Volatile internal var current: MainActivity? = null
        @Volatile internal var systemBars: SystemBars? = null

        internal fun applySystemBars(activity: Activity, bars: SystemBars) {
            val window = activity.window
            window.decorView.setBackgroundColor(bars.color)
            // Android lays a translucent scrim over the 3-button bar; the theme already contrasts.
            if (Build.VERSION.SDK_INT >= 29) window.isNavigationBarContrastEnforced = false
            activity.findViewById<View>(android.R.id.content)?.setBackgroundColor(bars.color)
            WindowCompat.getInsetsController(window, window.decorView).apply {
                isAppearanceLightStatusBars = !bars.dark
                isAppearanceLightNavigationBars = !bars.dark
            }
        }

        private const val MAX_SHARED_TEXT_LENGTH = 32 * 1024
        private val sharedUrl = Regex("""(?:^|\s)(https?://\S+)""", RegexOption.IGNORE_CASE)
        private val pendingSharedLink = AtomicReference<String?>()

        internal fun takeSharedLink(): String? = pendingSharedLink.getAndSet(null)
    }
}
