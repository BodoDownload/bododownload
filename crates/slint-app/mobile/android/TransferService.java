package com.bododownload.client.slint;

import android.app.*;
import android.content.*;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

public final class TransferService extends Service {
    static final String ACTIVE = "active-downloads";
    static final String FINISHED = "finished-downloads";
    private static final int ONGOING = 1;
    private static boolean requested, waiting, starting;
    private static TransferService current;

    @Override public IBinder onBind(Intent intent) { return null; }

    // Calls are serialized on the Android main thread. A pending start must
    // always promote the service before a fast completion can shut it down.
    static void update(Context context, boolean active, boolean idle) {
        boolean changed = waiting != idle;
        requested = active;
        waiting = idle;
        if (active && !starting && current == null) {
            try {
                Intent service = new Intent(context, TransferService.class);
                if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(service);
                else context.startService(service);
                starting = true;
            } catch (IllegalStateException | SecurityException denied) {
                android.util.Log.w("BodoDownload", "Cannot start background transfer service", denied);
            }
        } else if (!active && current != null) {
            current.stopSelf();
            current = null;
        } else if (active && changed && current != null) {
            context.getSystemService(NotificationManager.class).notify(ONGOING, ongoing(context));
        }
    }

    // Android refuses a start from the background, for example when the network
    // returns there. Ask again once the app is open.
    static void resume(Context context) {
        if (requested) update(context, true, waiting);
    }

    private static Notification ongoing(Context context) {
        return notification(context, ACTIVE).setContentTitle("BodoDownload")
            .setContentText(waiting ? "Waiting to continue" : "Downloading files").setOngoing(true).build();
    }

    static Notification.Builder notification(Context context, String channel) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        boolean active = ACTIVE.equals(channel);
        if (Build.VERSION.SDK_INT >= 26) manager.createNotificationChannel(new NotificationChannel(channel,
            active ? "Active downloads" : "Download results",
            active ? NotificationManager.IMPORTANCE_LOW : NotificationManager.IMPORTANCE_DEFAULT));
        Intent open = new Intent(context, DownloadActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        return (Build.VERSION.SDK_INT >= 26 ? new Notification.Builder(context, channel) : new Notification.Builder(context))
            .setSmallIcon(active ? android.R.drawable.stat_sys_download : android.R.drawable.stat_sys_download_done)
            .setContentIntent(PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .setOnlyAlertOnce(true);
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        Notification note = ongoing(this);
        starting = false;
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(ONGOING, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
            } else { startForeground(ONGOING, note); }
        } catch (IllegalStateException denied) {
            // Android 15 refuses once the app has used its background time for the day.
            android.util.Log.w("BodoDownload", "Cannot continue in the background", denied);
            onTimeout(startId, 0);
            return START_NOT_STICKY;
        }
        current = this;
        if (!requested) { stopSelf(startId); current = null; }
        return START_NOT_STICKY;
    }

    // Android ends the app with an error unless the service stops within seconds. A process that
    // Android restarted for the service alone has no queue to pause, and never set requested.
    @Override public void onTimeout(int startId, int type) {
        boolean paused = requested;
        requested = false;
        if (current == this) current = null;
        stopSelf();
        if (paused) TransferHost.timedOut();
    }

    @Override public void onDestroy() {
        if (current == this) current = null;
        super.onDestroy();
    }
}
