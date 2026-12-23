package com.bododownload.client.slint;

import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

// What the queue needs from Android with or without a window. Swiping the app
// away destroys the activity, so this may only hold the application context.
public final class TransferHost {
    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());

    TransferHost(Context context) { this.context = context.getApplicationContext(); }

    // The service ran out of time. Only a process that opened the queue calls this.
    static native void timedOut();

    public void show(boolean active, boolean waiting) {
        main.post(() -> {
            TransferService.update(context, active, waiting);
            if (active && DownloadActivity.current != null) DownloadActivity.current.askToNotify();
        });
    }

    public void finished(String title, String name) {
        if (Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission("android.permission.POST_NOTIFICATIONS") != 0) return;
        context.getSystemService(NotificationManager.class).notify(name, 2,
            TransferService.notification(context, TransferService.FINISHED)
                .setContentTitle(title).setContentText(name).setAutoCancel(true).build());
    }

    // Same two-bit encoding as the Apple adapter. Never requires location or an SSID.
    public int transferConditions() {
        android.net.ConnectivityManager manager = context.getSystemService(android.net.ConnectivityManager.class);
        android.net.NetworkCapabilities path = manager.getNetworkCapabilities(manager.getActiveNetwork());
        boolean wifi = path != null && path.hasTransport(android.net.NetworkCapabilities.TRANSPORT_WIFI);
        Intent battery = context.registerReceiver(null,
            new android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        int plugged = battery == null ? -1 : battery.getIntExtra(android.os.BatteryManager.EXTRA_PLUGGED, -1);
        return (path != null ? 2 : 1) | ((wifi ? 2 : 1) << 2)
            | ((plugged < 0 ? 0 : plugged == 0 ? 1 : 2) << 4);
    }

    public String publishDownload(String id, String stage, String name, String folder) throws java.io.IOException {
        return SavedDownloads.publish(context, id, new java.io.File(stage), name, folder);
    }

    public int downloadDescriptor(String id) throws java.io.IOException {
        return SavedDownloads.descriptor(context, id);
    }

    public void removeDownload(String id, String name, long size, boolean delete) throws java.io.IOException {
        SavedDownloads.remove(context, id, name, size, delete);
    }

    public void discardDownload(String id) throws java.io.IOException {
        SavedDownloads.discard(context, id);
    }
}
