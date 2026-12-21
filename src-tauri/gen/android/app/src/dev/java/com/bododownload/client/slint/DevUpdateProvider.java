package com.bododownload.client.slint;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.widget.Toast;
import java.io.File;
import java.io.IOException;
import java.util.Arrays;

// This provider and its permission exist only in the numbered Dev APK.
// Grant the system installer read access to exactly one verified package.
public final class DevUpdateProvider extends PrivateDownloadProvider {
    static final String DEV = "com.bododownload.client.dev";
    private static final String APK = "BodoDownload-Dev.apk";
    private static final String MIME = "application/vnd.android.package-archive";
    private static volatile boolean observing;

    @Override public boolean onCreate() {
        // The provider belongs exclusively to the numbered Dev source set.
        Context context = getContext();
        if (!(context instanceof Application) && context != null)
            context = context.getApplicationContext();
        if (context instanceof Application && DEV.equals(context.getPackageName())) {
            DevUpdateSession.observe((Application) context);
            observing = true;
        }
        return super.onCreate();
    }

    private static Uri assetUri(String build) {
        return new Uri.Builder().scheme("content").authority(DEV + ".dev-update")
            .appendPath(build).appendPath(APK).build();
    }

    private static File asset(Context context, String build) {
        if (!DEV.equals(context.getPackageName()) || !build.matches("[1-9][0-9]{0,9}"))
            throw new SecurityException("Invalid development build");
        try {
            // The framework may alias /data/user/0 to /data/data. Resolve
            // that trusted root first, then reject aliases below it.
            File file = new File(context.getDataDir().getCanonicalFile(), "dev-updates/" + build + "/" + APK);
            if (file.isFile() && file.equals(file.getCanonicalFile())) return file;
        } catch (IOException ignored) {}
        throw new SecurityException("Missing development update");
    }

    @Override File file(Uri uri) {
        if (uri.getPathSegments().size() != 2) throw new SecurityException("Invalid URI");
        String build = uri.getPathSegments().get(0);
        if (!assetUri(build).equals(uri)) throw new SecurityException("Invalid URI");
        return asset(getContext(), build);
    }

    @Override public String getType(Uri uri) { return MIME; }

    @SuppressWarnings("deprecation")
    private static Signature[] signers(PackageInfo info) {
        if (Build.VERSION.SDK_INT < 28) return info.signatures;
        return info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners();
    }

    @SuppressWarnings("deprecation")
    private static long version(PackageInfo info) {
        return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
    }

    private static boolean matches(PackageManager manager, File apk, String build) {
        int flags = Build.VERSION.SDK_INT >= 28
            ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
        try {
            PackageInfo installed = manager.getPackageInfo(DEV, flags);
            PackageInfo update = manager.getPackageArchiveInfo(apk.getPath(), flags);
            if (update == null || !DEV.equals(update.packageName)
                || version(update) != 1000L + Long.parseLong(build)
                || version(update) <= version(installed) || update.versionName == null
                || !update.versionName.endsWith("-dev." + build)) return false;
            Signature[] trusted = signers(installed);
            return trusted != null && trusted.length == 1 && Arrays.equals(trusted, signers(update));
        } catch (PackageManager.NameNotFoundException | RuntimeException unavailable) {
            return false;
        }
    }

    private static File candidate(Activity activity, String path) {
        File file = new File(path);
        File parent = file.getParentFile();
        if (parent == null || activity.isFinishing() || activity.isDestroyed()) return null;
        String build = parent.getName();
        File apk = asset(activity, build);
        if (!apk.equals(file) && !new File(activity.getDataDir(), "dev-updates/" + build + "/" + APK).equals(file))
            return null;
        return apk;
    }

    // Called only on a worker. Never request permission or start an activity here.
    public static int installInBackground(Activity activity, String path, byte[] digest) {
        if (digest == null || digest.length != 32 || Build.VERSION.SDK_INT < 31
            || !observing || DevUpdateSession.manualRequested() || !DEV.equals(activity.getPackageName())
            || !activity.getPackageManager().canRequestPackageInstalls())
            return DevUpdateSession.MANUAL;
        if (!DevUpdateSession.backgrounded()) return DevUpdateSession.VISIBLE;
        File apk = candidate(activity, path);
        if (apk == null || !matches(activity.getPackageManager(), apk, apk.getParentFile().getName()))
            return DevUpdateSession.MANUAL;
        return DevUpdateSession.install(activity, apk, digest);
    }

    // Called from Slint after an explicit Update action. Leave the source
    // permission prompt and final install confirmation to Android.
    public static boolean install(Activity activity, String path) {
        File apk = candidate(activity, path);
        if (apk == null || DevUpdateSession.busy()) return false;
        String build = apk.getParentFile().getName();
        Intent view = new Intent(Intent.ACTION_VIEW).setDataAndType(assetUri(build), MIME)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        PackageManager manager = activity.getPackageManager();
        ResolveInfo installer = manager.resolveActivity(view,
            PackageManager.MATCH_DEFAULT_ONLY | PackageManager.MATCH_SYSTEM_ONLY);
        if (installer == null || installer.activityInfo == null || !installer.activityInfo.exported
            || "android".equals(installer.activityInfo.packageName)) return false;
        view.setClassName(installer.activityInfo.packageName, installer.activityInfo.name);

        // Reading signatures can take time on older phones. Keep it off
        // both Slint's event loop and Android's main looper.
        new Thread(() -> {
            boolean verified = matches(manager, apk, build);
            activity.runOnUiThread(() -> {
                if (activity.isFinishing() || activity.isDestroyed() || DevUpdateSession.backgrounded()) return;
                if (verified) {
                    try {
                        activity.startActivity(view);
                        DevUpdateSession.manualStarted();
                        return;
                    } catch (RuntimeException unavailable) { }
                }
                Toast.makeText(activity, verified ? "Could not open the Android installer."
                    : "This update does not match your installed Dev app.", Toast.LENGTH_LONG).show();
            });
        }, "verify-dev-update").start();
        return true;
    }
}
