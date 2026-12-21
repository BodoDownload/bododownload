package com.bododownload.client.slint;

import android.app.Activity;
import android.app.Application;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicReference;

import static com.bododownload.client.slint.DevUpdateProvider.DEV;

// Only the numbered Dev app includes this non-exported install result receiver.
public final class DevUpdateSession extends BroadcastReceiver {
    static final int VISIBLE = -1, MANUAL = 0, INSTALLED = 1;
    private static final String RESULT = DEV + ".UPDATE_RESULT";
    private static final AtomicReference<Attempt> ACTIVE = new AtomicReference<>();
    private static volatile boolean stopped;
    private static volatile boolean manual;

    private static final class Attempt {
        final CompletableFuture<Integer> result = new CompletableFuture<>();
        volatile int id = -1;
    }

    static void observe(Application app) {
        app.registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
            private int visible;

            @Override public void onActivityStarted(Activity activity) {
                visible++;
                stopped = false;
                Attempt attempt = ACTIVE.get();
                if (attempt != null) attempt.result.complete(VISIBLE);
            }

            @Override public void onActivityStopped(Activity activity) {
                // Never consider a cold start, rotation, scanner, or installer
                // transition an opportunity to replace the running app.
                stopped = --visible == 0 && !activity.isChangingConfigurations();
            }

            @Override public void onActivityResumed(Activity activity) {}
            @Override public void onActivityCreated(Activity activity, Bundle state) {}
            @Override public void onActivityPaused(Activity activity) {}
            @Override public void onActivityDestroyed(Activity activity) {}
            @Override public void onActivitySaveInstanceState(Activity activity, Bundle state) {}
        });
    }

    static boolean backgrounded() { return stopped; }
    // An explicit choice, including canceling the system prompt, takes
    // precedence over this process's single staged automatic update.
    static void manualStarted() { manual = true; }
    static boolean manualRequested() { return manual; }
    static boolean busy() { return ACTIVE.get() != null; }

    static int install(Activity activity, File apk, byte[] expected) {
        if (Build.VERSION.SDK_INT < 31 || Looper.myLooper() == Looper.getMainLooper()) return MANUAL;
        if (manual) return MANUAL;
        if (!backgrounded()) return VISIBLE;
        PackageManager manager = activity.getPackageManager();
        PackageInstaller installer = manager.getPackageInstaller();
        Attempt attempt = new Attempt();
        if (!ACTIVE.compareAndSet(null, attempt)) return VISIBLE;
        PendingIntent callback = null;
        boolean installed = false;
        try {
            // Match the verified artifact to the bytes sent into this session,
            // including if the staged path was replaced after verification.
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            long length = apk.length();
            PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            params.setAppPackageName(DEV);
            params.setSize(length);
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
            attempt.id = installer.createSession(params);
            try (PackageInstaller.Session session = installer.openSession(attempt.id)) {
                try (FileInputStream input = new FileInputStream(apk);
                     OutputStream output = session.openWrite("base.apk", 0, length)) {
                    byte[] buffer = new byte[64 * 1024];
                    long written = 0;
                    int n;
                    while ((n = input.read(buffer)) != -1) {
                        if (attempt.result.isDone()) return VISIBLE;
                        output.write(buffer, 0, n);
                        digest.update(buffer, 0, n);
                        written += n;
                    }
                    if (written != length || !MessageDigest.isEqual(expected, digest.digest())) return MANUAL;
                    session.fsync(output);
                }

                // Android 15+ requires a mutable receiver so PackageInstaller
                // can fill in the result. Target only this private component.
                Intent target = new Intent(activity, DevUpdateSession.class).setAction(RESULT);
                callback = PendingIntent.getBroadcast(activity, attempt.id, target,
                    PendingIntent.FLAG_CANCEL_CURRENT | PendingIntent.FLAG_MUTABLE);
                // Install constraints require installer-of-record access. A
                // first self-update of a sideloaded APK usually lacks that.
                boolean gentle = Build.VERSION.SDK_INT >= 34 && DEV.equals(
                    manager.getInstallSourceInfo(DEV).getInstallingPackageName());
                if (manual || !manager.canRequestPackageInstalls() || activity.isDestroyed()
                    || activity.isFinishing()) return MANUAL;
                if (!backgrounded() || attempt.result.isDone()) return VISIBLE;
                if (gentle) {
                    // Check now. Never leave a commit scheduled for later.
                    installer.commitSessionAfterInstallConstraintsAreMet(attempt.id,
                        callback.getIntentSender(), PackageInstaller.InstallConstraints.GENTLE_UPDATE, 0);
                } else {
                    session.commit(callback.getIntentSender());
                }
            }
            int result = attempt.result.get(60, TimeUnit.SECONDS);
            installed = result == INSTALLED;
            return result;
        } catch (InterruptedException cancelled) {
            Thread.currentThread().interrupt();
            return MANUAL;
        } catch (IOException | RuntimeException | NoSuchAlgorithmException | PackageManager.NameNotFoundException
                 | ExecutionException | TimeoutException unavailable) {
            return MANUAL;
        } finally {
            ACTIVE.compareAndSet(attempt, null);
            if (!installed && attempt.id >= 0) abandon(installer, attempt.id);
            if (callback != null) callback.cancel();
        }
    }

    private static void abandon(PackageInstaller installer, int id) {
        try {
            installer.abandonSession(id);
        } catch (RuntimeException alreadyClosed) { }
    }

    @Override public void onReceive(Context context, Intent intent) {
        if (!DEV.equals(context.getPackageName()) || !RESULT.equals(intent.getAction())) return;
        int id = intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1);
        if (id < 0) return;
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        Attempt attempt = ACTIVE.get();
        if (attempt != null && id == attempt.id) {
            // Pending confirmation returns control to the existing Update
            // button. The background receiver never opens system UI.
            attempt.result.complete(status == PackageInstaller.STATUS_SUCCESS ? INSTALLED : MANUAL);
        } else if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            // A process death may have removed the waiting worker.
            abandon(context.getPackageManager().getPackageInstaller(), id);
        }
    }
}
