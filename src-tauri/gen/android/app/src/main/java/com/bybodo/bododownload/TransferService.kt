package com.bybodo.bododownload

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.content.ContextCompat

class TransferService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        synchronized(lifecycleLock) {
            val notification = transferNotification()
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
            startPending = false
            if (!requested) stopSelf(startId)
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf(startId)
    }

    @Suppress("DEPRECATION")
    private fun transferNotification(): Notification {
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, getString(R.string.transfer_channel), NotificationManager.IMPORTANCE_LOW)
            )
            Notification.Builder(this, CHANNEL_ID)
        } else {
            Notification.Builder(this).setPriority(Notification.PRIORITY_LOW)
        }
        val activity = Intent(this, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val content = PendingIntent.getActivity(this, 0, activity, PendingIntent.FLAG_IMMUTABLE)
        return builder
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(getString(R.string.transfer_notification_title))
            .setContentText(getString(R.string.transfer_notification_detail))
            .setContentIntent(content)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .build()
    }

    companion object {
        private const val CHANNEL_ID = "download_transfers"
        private const val NOTIFICATION_ID = 214
        private val lifecycleLock = Any()
        private var requested = false
        private var startPending = false

        internal fun requestStart(context: Context) {
            synchronized(lifecycleLock) {
                requested = true
                if (startPending) return
                startPending = true
                try {
                    checkNotNull(ContextCompat.startForegroundService(context, Intent(context, TransferService::class.java)))
                } catch (error: RuntimeException) {
                    startPending = false
                    requested = false
                    throw error
                }
            }
        }

        internal fun requestStop(context: Context) {
            synchronized(lifecycleLock) {
                requested = false
                // A pending foreground start must promote the service before it can stop.
                if (!startPending) context.stopService(Intent(context, TransferService::class.java))
            }
        }
    }
}
