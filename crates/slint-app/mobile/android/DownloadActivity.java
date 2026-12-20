package com.bododownload.client.slint;

import android.app.NativeActivity;
import android.app.NotificationManager;
import android.os.Build;
import android.os.Bundle;
import java.net.URI;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import android.content.Intent;
import android.net.Uri;
import android.view.WindowManager.LayoutParams;
import android.widget.Toast;

public final class DownloadActivity extends NativeActivity {
    // NativeActivity opens the library for its C entry point. Register the
    // same library with this class loader for Java-to-Rust callbacks too.
    private void loadNativeLibrary() {
        try {
            android.content.pm.ActivityInfo info = getPackageManager().getActivityInfo(
                new android.content.ComponentName(this, DownloadActivity.class),
                android.content.pm.PackageManager.GET_META_DATA);
            System.loadLibrary(info.metaData.getString("android.app.lib_name"));
        } catch (android.content.pm.PackageManager.NameNotFoundException missing) {
            throw new IllegalStateException(missing);
        }
    }
    private static final int SCAN = 104;
    private String shared;
    static volatile boolean attached;
    static native void event(String action, String value);
    static native void keyboardInset(int pixels);
    private boolean asked;

    @Override protected void onCreate(Bundle state) {
        loadNativeLibrary();
        readShare(getIntent());
        super.onCreate(state);
        // NativeActivity resets the manifest's soft input mode. Let Slint
        // explicitly request input, including when returning via the launcher.
        getWindow().setSoftInputMode(LayoutParams.SOFT_INPUT_ADJUST_RESIZE
            | LayoutParams.SOFT_INPUT_STATE_HIDDEN);
        if (Build.VERSION.SDK_INT < 29 &&
            checkSelfPermission(android.Manifest.permission.WRITE_EXTERNAL_STORAGE) != 0) {
            requestPermissions(new String[]{android.Manifest.permission.WRITE_EXTERNAL_STORAGE}, 105);
        }
    }

    private void attachWindow() {
        if (isFinishing() || isDestroyed()) return;
        attached = true;
        // Slint installs a default Back callback while attaching its input
        // view. Register ours afterwards at normal priority so the keyboard
        // can still consume Back first, even when no Slint item has focus.
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::onBackPressed);
        }
        if (Build.VERSION.SDK_INT >= 30) {
            new KeyboardInsets(findViewById(android.R.id.content));
        }
        deliverShare();
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        readShare(intent);
        deliverShare();
    }

    private void readShare(Intent intent) {
        if (intent == null || !Intent.ACTION_SEND.equals(intent.getAction()) ||
            !"text/plain".equals(intent.getType()) ||
            (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) return;
        try {
            CharSequence text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
            intent.removeExtra(Intent.EXTRA_TEXT);
            if (text == null || text.length() > 8192) return;
            Matcher match = Pattern.compile("(?:^|\\s)(https?://\\S+)", Pattern.CASE_INSENSITIVE).matcher(text);
            StringBuilder links = new StringBuilder();
            while (match.find()) {
                URI uri = URI.create(match.group(1));
                if (uri.getHost() == null || uri.getRawUserInfo() != null) return;
                if (links.length() > 0) links.append(' ');
                links.append(uri.toString().split("#", 2)[0]);
            }
            if (links.length() > 0) shared = links.toString();
        } catch (IllegalArgumentException | android.os.BadParcelableException ignored) { }
    }

    private void deliverShare() {
        if (attached && shared != null) {
            event("share", shared);
            shared = null;
        }
    }

    @Override public void onBackPressed() {
        if (attached) event("back", "");
        else moveTaskToBack(true);
    }

    @Override protected void onDestroy() {
        attached = false;
        TransferService.update(this, false);
        super.onDestroy();
    }

    public boolean installedFromPlay() {
        try {
            String installer = Build.VERSION.SDK_INT >= 30 ?
                getPackageManager().getInstallSourceInfo(getPackageName()).getInstallingPackageName() :
                getPackageManager().getInstallerPackageName(getPackageName());
            return "com.android.vending".equals(installer);
        } catch (Exception missing) { return false; }
    }

    // Resolve only handlers visible to this app. No file access or chooser UI.
    public byte[] handlerIcon(String extension, int edge) {
        try {
            String mime = android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension);
            if (mime == null) return null;
            Intent view = new Intent(Intent.ACTION_VIEW).setDataAndType(
                Uri.parse("content://" + getPackageName() + "/file." + extension), mime);
            android.content.pm.PackageManager pm = getPackageManager();
            android.content.pm.ResolveInfo match = pm.resolveActivity(view,
                android.content.pm.PackageManager.MATCH_DEFAULT_ONLY);
            if (match == null || match.activityInfo == null ||
                    "android".equals(match.activityInfo.packageName)) return null;
            android.graphics.drawable.Drawable icon = match.loadIcon(pm);
            if (icon == null) return null;
            android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(
                edge, edge, android.graphics.Bitmap.Config.ARGB_8888);
            icon.setBounds(0, 0, edge, edge);
            icon.draw(new android.graphics.Canvas(bitmap));
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, out);
            return out.toByteArray();
        } catch (RuntimeException missing) { return null; }
    }

    public boolean reduceMotion() {
        return Build.VERSION.SDK_INT >= 26 ? !android.animation.ValueAnimator.areAnimatorsEnabled()
            : android.provider.Settings.Global.getFloat(getContentResolver(),
                android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f;
    }

    public void dispatch(String action, String value) {
        runOnUiThread(() -> {
            switch (action) {
                case "update":
                    try {
                        if (value.startsWith("https://")) startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(value)));
                    } catch (android.content.ActivityNotFoundException missing) {
                        Toast.makeText(this, "Could not open the update.", Toast.LENGTH_LONG).show();
                    }
                    break;
                case "attach":
                    attachWindow();
                    break;
                case "scan":
                    if (checkSelfPermission(android.Manifest.permission.CAMERA) == 0)
                        startActivityForResult(new Intent(this, ScanActivity.class), SCAN);
                    else requestPermissions(new String[]{android.Manifest.permission.CAMERA}, SCAN);
                    break;
                case "background":
                    moveTaskToBack(true);
                    break;
                case "active":
                    boolean active = "yes".equals(value);
                    TransferService.update(this, active);
                    if (active && !asked && Build.VERSION.SDK_INT >= 33 &&
                        checkSelfPermission("android.permission.POST_NOTIFICATIONS") != 0 &&
                        !shouldShowRequestPermissionRationale("android.permission.POST_NOTIFICATIONS")) {
                        // An earlier denial survives activity recreation. Do not
                        // ask again just because a transfer was resumed.
                        asked = true;
                        requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 103);
                    }
                    break;
                case "Download finished":
                case "Download failed":
                case "Download needs a fresh link":
                    if (Build.VERSION.SDK_INT < 33 || checkSelfPermission("android.permission.POST_NOTIFICATIONS") == 0) {
                        getSystemService(NotificationManager.class).notify(value, 2,
                            TransferService.notification(this, TransferService.FINISHED)
                              .setContentTitle(action).setContentText(value).setAutoCancel(true).build());
                    }
                    break;
            }
        });
    }

    @Override public void onRequestPermissionsResult(int code, String[] permissions, int[] granted) {
        super.onRequestPermissionsResult(code, permissions, granted);
        if (code != SCAN) return;
        if (granted.length > 0 && granted[0] == 0) dispatch("scan", "");
        else event("scanned", "");
    }

    // Same two-bit encoding as the Apple adapter. Never requires location or an SSID.
    public int transferConditions() {
        android.net.ConnectivityManager manager = getSystemService(android.net.ConnectivityManager.class);
        android.net.NetworkCapabilities path = manager.getNetworkCapabilities(manager.getActiveNetwork());
        boolean wifi = path != null && path.hasTransport(android.net.NetworkCapabilities.TRANSPORT_WIFI);
        android.content.Intent battery = registerReceiver(null,
            new android.content.IntentFilter(android.content.Intent.ACTION_BATTERY_CHANGED));
        int plugged = battery == null ? -1 : battery.getIntExtra(android.os.BatteryManager.EXTRA_PLUGGED, -1);
        return (path != null ? 2 : 1) | ((wifi ? 2 : 1) << 2)
            | ((plugged < 0 ? 0 : plugged == 0 ? 1 : 2) << 4);
    }

    public String publishDownload(String id, String stage, String name, String folder) throws java.io.IOException {
        return SavedDownloads.publish(this, id, new java.io.File(stage), name, folder);
    }

    public void openDownload(String id, String name, boolean legacy) {
        runOnUiThread(() -> SavedDownloads.open(this, id, name, legacy));
    }

    public int downloadDescriptor(String id) throws java.io.IOException {
        return SavedDownloads.descriptor(this, id);
    }

    public void removeDownload(String id, String name, long size, boolean delete) throws java.io.IOException {
        SavedDownloads.remove(this, id, name, size, delete);
    }

    @Override protected void onActivityResult(int code, int status, Intent data) {
        super.onActivityResult(code, status, data);
        if (code == SCAN && status == RESULT_OK && data != null)
            event("scanned", data.getStringExtra("code"));
    }
}
