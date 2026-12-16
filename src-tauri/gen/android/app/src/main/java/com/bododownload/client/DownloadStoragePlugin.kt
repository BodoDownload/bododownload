package com.bododownload.client

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.provider.DocumentsContract
import android.webkit.MimeTypeMap
import androidx.activity.result.ActivityResult
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.PermissionState
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.io.IOException
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

@InvokeArg
class SaveCopyArgs {
    lateinit var source: String
    lateinit var fileName: String
}

@InvokeArg
class SystemBarsArgs {
    lateinit var background: String
    var dark: Boolean = false
}

@InvokeArg
class LocalNetworkArgs {
    var ask: Boolean = false
}

@TauriPlugin(
    permissions = [
        Permission(strings = ["android.permission.ACCESS_LOCAL_NETWORK"], alias = LOCAL_NETWORK),
    ],
)
class DownloadStoragePlugin(private val activity: Activity) : Plugin(activity) {
    private val copying = AtomicBoolean()
    private val exporter = Executors.newSingleThreadExecutor()

    @Command
    fun saveCopy(invoke: Invoke) {
        if (!copying.compareAndSet(false, true)) {
            invoke.reject("Finish saving the current copy first.")
            return
        }
        try {
            val args = invoke.parseArgs(SaveCopyArgs::class.java)
            val extension = args.fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
            val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
                    ?: "application/octet-stream"
                putExtra(Intent.EXTRA_TITLE, args.fileName)
            }
            startActivityForResult(invoke, intent, "documentCreated")
        } catch (_: Exception) {
            copying.set(false)
            invoke.reject("Android could not open the save dialog.")
        }
    }

    @ActivityCallback
    fun documentCreated(invoke: Invoke, result: ActivityResult) {
        val destination = result.data?.data
        if (result.resultCode == Activity.RESULT_CANCELED) {
            copying.set(false)
            resolveSaved(invoke, false)
            return
        }
        if (result.resultCode != Activity.RESULT_OK || destination == null) {
            copying.set(false)
            invoke.reject("Android did not return a destination.")
            return
        }

        val resolver = activity.applicationContext.contentResolver
        exporter.execute {
            try {
                val args = invoke.parseArgs(SaveCopyArgs::class.java)
                File(args.source).inputStream().use { input ->
                    val target = resolver.openOutputStream(destination, "w")
                        ?: throw IOException("The destination cannot be opened.")
                    target.use { output -> input.copyTo(output, 128 * 1024) }
                }
                resolveSaved(invoke, true)
            } catch (_: Exception) {
                runCatching { DocumentsContract.deleteDocument(resolver, destination) }
                invoke.reject("Android could not save the copy. Try choosing another folder.")
            } finally {
                copying.set(false)
            }
        }
    }

    private fun resolveSaved(invoke: Invoke, saved: Boolean) {
        val result = JSObject()
        result.put("saved", saved)
        invoke.resolve(result)
    }

    /**
     * Whether BodoDownload may reach paired computers. Android 17 blocks the local network until
     * the person allows it; with `ask` the system dialog is shown when it can still be.
     */
    @Command
    fun localNetwork(invoke: Invoke) {
        val args = invoke.parseArgs(LocalNetworkArgs::class.java)
        if (Build.VERSION.SDK_INT < LOCAL_NETWORK_SDK || localNetworkGranted()) {
            invoke.resolve(JSObject().put("granted", true))
        } else if (args.ask) {
            requestPermissionForAlias(LOCAL_NETWORK, invoke, "localNetworkAnswered")
        } else {
            invoke.resolve(JSObject().put("granted", false))
        }
    }

    @PermissionCallback
    private fun localNetworkAnswered(invoke: Invoke) {
        invoke.resolve(JSObject().put("granted", localNetworkGranted()))
    }

    private fun localNetworkGranted() = getPermissionState(LOCAL_NETWORK) == PermissionState.GRANTED

    @Command
    fun installSource(invoke: Invoke) {
        try {
            val packages = activity.packageManager
            val installer = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                packages.getInstallSourceInfo(activity.packageName).installingPackageName
            } else {
                @Suppress("DEPRECATION")
                packages.getInstallerPackageName(activity.packageName)
            }
            val result = JSObject()
            result.put("play", installer == "com.android.vending")
            invoke.resolve(result)
        } catch (_: Exception) {
            invoke.reject("Could not check where this app was installed.")
        }
    }

    /**
     * Android 13+ hides the download notification until the person allows notifications. Ask the
     * first time a download starts in this session; the transfer runs either way.
     */
    private fun askToShowProgress() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || !askedForNotifications.compareAndSet(false, true)) return
        val granted = ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        if (!granted) {
            activity.runOnUiThread {
                ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFICATIONS_REQUEST)
            }
        }
    }

    @Command
    fun takeSharedLink(invoke: Invoke) {
        val result = JSObject()
        MainActivity.takeSharedLink()?.let { result.put("url", it) }
        invoke.resolve(result)
    }

    @Command
    fun beginTransfers(invoke: Invoke) {
        try {
            TransferService.requestStart(activity.applicationContext)
            askToShowProgress()
            invoke.resolve()
        } catch (_: IllegalStateException) {
            invoke.reject("Open BodoDownload to run transfers in the background.")
        } catch (_: SecurityException) {
            invoke.reject("Android did not allow a background transfer.")
        }
    }

    // The app draws edge to edge and pads its WebView clear of the system bars, so the
    // window behind them shows. Paint it with the theme and pick readable bar icons.
    @Command
    fun setSystemBars(invoke: Invoke) {
        val args = invoke.parseArgs(SystemBarsArgs::class.java)
        val color = try {
            Color.parseColor(args.background)
        } catch (_: IllegalArgumentException) {
            invoke.reject("The theme colour could not be read.")
            return
        }
        val bars = MainActivity.SystemBars(color, args.dark)
        MainActivity.systemBars = bars
        // After a swipe from Recents the app reopens in a new activity; this plugin keeps the first.
        val target = MainActivity.current ?: activity
        target.runOnUiThread {
            MainActivity.applySystemBars(target, bars)
            invoke.resolve()
        }
    }

    @Command
    fun endTransfers(invoke: Invoke) {
        TransferService.requestStop(activity.applicationContext)
        invoke.resolve()
    }
}

private const val LOCAL_NETWORK = "localNetwork"
private const val NOTIFICATIONS_REQUEST = 4214
private val askedForNotifications = AtomicBoolean()

/** Android 17, the first release that asks for local network access. */
private const val LOCAL_NETWORK_SDK = 37
