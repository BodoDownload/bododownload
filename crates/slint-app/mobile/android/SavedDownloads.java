package com.bododownload.client.slint;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.provider.MediaStore;
import android.provider.MediaStore.MediaColumns;
import android.webkit.MimeTypeMap;
import android.widget.Toast;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.Locale;

// Only the system URI is durable on scoped storage. Never guess a public
// pathname from a title, which can be changed to avoid a name collision.
final class SavedDownloads {
    private static final boolean SCOPED = Build.VERSION.SDK_INT >= 29;
    // MediaStore has no pending state before Android 10. An entry with this
    // suffix marks a copy that was not finished yet.
    private static final String COPYING = ".copying";

    private static SharedPreferences index(Context context) {
        return context.getSharedPreferences("saved-downloads", Context.MODE_PRIVATE);
    }

    static String mime(String name) {
        String ext = name.substring(name.lastIndexOf('.') + 1).toLowerCase(Locale.ROOT);
        String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
        return type == null ? "application/octet-stream" : type;
    }

    private static Uri lookup(Context context, String id) {
        String text = index(context).getString(id, null);
        return text == null ? null : Uri.parse(text);
    }

    private static Uri reserve(Context context, String name, String folder) throws IOException {
        ContentValues values = new ContentValues();
        values.put(MediaColumns.DISPLAY_NAME, name);
        values.put(MediaColumns.MIME_TYPE, mime(name));
        String relative = Environment.DIRECTORY_DOWNLOADS + "/BodoDownload/" + folder;
        if (SCOPED) {
            values.put(MediaColumns.RELATIVE_PATH, relative);
            values.put(MediaColumns.IS_PENDING, 1);
            return context.getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
        }
        // Before Android 10 MediaStore has neither Downloads nor pending
        // reservations. Allocate exclusively, including against other apps.
        File dir = new File(Environment.getExternalStorageDirectory(), relative);
        if (!dir.mkdirs() && !dir.isDirectory()) throw new IOException("No Downloads folder");
        int dot = name.lastIndexOf('.');
        if (dot < 1) dot = name.length();
        for (int n = 0; n < 10000; ++n) {
            String candidate = n == 0 ? name : name.substring(0, dot) + " (" + n + ")" + name.substring(dot);
            File dest = new File(dir, candidate);
            if (!dest.createNewFile()) continue;
            values.put(MediaColumns.DATA, dest.getAbsolutePath());
            values.put(MediaColumns.DISPLAY_NAME, candidate);
            Uri uri = null;
            try {
                uri = context.getContentResolver().insert(MediaStore.Files.getContentUri("external"), values);
                return uri;
            } finally {
                if (uri == null) dest.delete();
            }
        }
        throw new IOException("No available file name");
    }

    private static final class Item {
        String name;
        long size;
        boolean pending;
    }

    private static Item item(Context context, String id, Uri uri) throws IOException {
        String[] columns = SCOPED
            ? new String[]{MediaColumns.DISPLAY_NAME, MediaColumns.SIZE, MediaColumns.IS_PENDING}
            : new String[]{MediaColumns.DISPLAY_NAME, MediaColumns.SIZE};
        try (Cursor c = context.getContentResolver().query(uri, columns, null, null, null)) {
            if (c == null) throw new IOException("Storage is unavailable");
            if (!c.moveToFirst()) return null;
            Item result = new Item();
            result.name = c.getString(0);
            result.size = c.getLong(1);
            result.pending = SCOPED ? c.getInt(2) == 1 : index(context).contains(id + COPYING);
            return result;
        }
    }

    // Before Android 10 MediaStore can drop its entry and leave the file behind.
    // Delete the file first, so that a failure can be tried again.
    private static boolean deleteItem(ContentResolver resolver, Uri uri) throws IOException {
        if (!SCOPED) {
            String path = null;
            try (Cursor c = resolver.query(uri, new String[]{MediaColumns.DATA}, null, null, null)) {
                if (c != null && c.moveToFirst()) path = c.getString(0);
            }
            if (path == null) return false;
            File file = new File(path).getCanonicalFile();
            File folder = new File(Environment.getExternalStorageDirectory(),
                Environment.DIRECTORY_DOWNLOADS + "/BodoDownload").getCanonicalFile();
            if (!file.getPath().startsWith(folder.getPath() + File.separator)) return false;
            if (!file.delete() && file.exists()) return false;
        }
        return resolver.delete(uri, null, null) == 1;
    }

    static String publish(Context context, String id, File stage, String name, String folder) throws IOException {
        ContentResolver resolver = context.getContentResolver();
        SharedPreferences prefs = index(context);
        Uri uri = lookup(context, id);
        if (uri != null) {
            Item old = item(context, id, uri);
            if (old == null) uri = null;
            else if (!old.pending) {
                if (old.size != stage.length()) throw new IOException("Saved file has changed");
                return old.name;
            }
        }
        if (uri == null) {
            uri = reserve(context, name, folder);
            if (uri == null) throw new IOException("No download destination");
        }
        boolean visible = false;
        try {
            // Commit the reservation first. A restart can resume a pending copy
            // or recognize an already published file before the queue journal catches up.
            SharedPreferences.Editor entry = prefs.edit().putString(id, uri.toString());
            if (!SCOPED) entry.putBoolean(id + COPYING, true);
            if (!entry.commit()) throw new IOException("No journal");
            try (FileInputStream in = new FileInputStream(stage);
                 ParcelFileDescriptor fd = resolver.openFileDescriptor(uri, "wt")) {
                if (fd == null) throw new IOException("No output");
                try (FileOutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(fd)) {
                    byte[] bytes = new byte[256 * 1024];
                    int count;
                    long total = 0;
                    while ((count = in.read(bytes)) != -1) {
                        out.write(bytes, 0, count);
                        total += count;
                    }
                    out.getFD().sync();
                    if (total != stage.length() || fd.getStatSize() != total) throw new IOException("Incomplete copy");
                }
            }
            ContentValues update = new ContentValues();
            if (SCOPED) update.put(MediaColumns.IS_PENDING, 0);
            else update.put(MediaColumns.SIZE, stage.length());
            if (resolver.update(uri, update, null, null) != 1) throw new IOException("Publish failed");
            if (!SCOPED && !prefs.edit().remove(id + COPYING).commit()) throw new IOException("No journal");
            visible = true;
            Item saved = item(context, id, uri);
            if (saved == null || saved.pending || saved.size != stage.length()) throw new IOException("Could not verify download");
            return saved.name;
        } finally {
            if (!visible) {
                // Keep the entry when the copy stays, and report the first error.
                try {
                    if (deleteItem(resolver, uri)) prefs.edit().remove(id).remove(id + COPYING).commit();
                } catch (IOException | RuntimeException ignored) { }
            }
        }
    }

    static void open(Activity activity, String id, String name, boolean legacy) {
        try {
            Uri uri = legacy ? PrivateDownloadProvider.uri(activity, name) : lookup(activity, id);
            if (uri == null) throw new IOException("Missing download");
            if (!legacy) {
                Item saved = item(activity, id, uri);
                if (saved == null || saved.pending || !name.equals(saved.name)) throw new IOException("Missing download");
            }
            Intent view = new Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime(name))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            activity.startActivity(view);
        } catch (android.content.ActivityNotFoundException missing) {
            Toast.makeText(activity, "No app can open this file type.", Toast.LENGTH_LONG).show();
        } catch (IOException | RuntimeException missing) {
            Toast.makeText(activity, "Could not open this file. Check Downloads.", Toast.LENGTH_LONG).show();
        }
    }

    static int descriptor(Context context, String id) throws IOException {
        Uri uri = lookup(context, id);
        if (uri == null) return -1;
        try (ParcelFileDescriptor fd = context.getContentResolver().openFileDescriptor(uri, "r")) {
            return fd == null ? -1 : fd.detachFd();
        }
    }

    static void remove(Context context, String id, String name, long size, boolean delete) throws IOException {
        Uri uri = lookup(context, id);
        if (delete) {
            if (uri == null) throw new IOException("Unknown download");
            Item saved = item(context, id, uri);
            if (saved != null && (saved.pending || !name.equals(saved.name) || saved.size != size ||
                    !deleteItem(context.getContentResolver(), uri))) throw new IOException("Download changed");
            return;
        }
        // Keep the URI until the queue journal has committed the removal.
        index(context).edit().remove(id).remove(id + COPYING).apply();
    }

    // A download that never completed can still own a copy that was cut short.
    static void discard(Context context, String id) throws IOException {
        Uri uri = lookup(context, id);
        if (uri == null) return;
        Item saved = item(context, id, uri);
        if (saved != null && saved.pending && !deleteItem(context.getContentResolver(), uri))
            throw new IOException("Could not delete the copy");
        index(context).edit().remove(id).remove(id + COPYING).apply();
    }
}
