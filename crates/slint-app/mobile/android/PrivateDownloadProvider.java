package com.bododownload.client.slint;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;

// Old releases kept completed files beside private checkpoints. Give a viewer
// a temporary read grant for one explicitly opened file without publishing it.
public final class PrivateDownloadProvider extends ContentProvider {
    static Uri uri(Context context, String name) {
        return new Uri.Builder().scheme("content").authority(context.getPackageName() + ".private-download")
            .appendPath(name).build();
    }

    @Override public boolean onCreate() { return true; }

    private File file(Uri uri) {
        String name = uri.getLastPathSegment();
        if (name == null || name.startsWith(".bododownload-") || !uri(getContext(), name).equals(uri))
            throw new SecurityException("Invalid name");
        Context context = getContext();
        File root = context.getPackageName().endsWith(".slint") ? context.getFilesDir() : context.getDataDir();
        try {
            File dir = new File(root, "downloads").getCanonicalFile();
            File file = new File(dir, name);
            if (file.isFile() && file.equals(file.getCanonicalFile()) && dir.equals(file.getParentFile())) return file;
        } catch (IOException ignored) {}
        throw new SecurityException("Invalid file");
    }

    @Override public String getType(Uri uri) { return SavedDownloads.mime(file(uri).getName()); }
    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new FileNotFoundException("Read only");
        return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override public Cursor query(Uri uri, String[] projection, String selection, String[] args, String sort) {
        File file = file(uri);
        String[] fields = projection == null
            ? new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE} : projection;
        MatrixCursor result = new MatrixCursor(fields, 1);
        MatrixCursor.RowBuilder row = result.newRow();
        for (String field : fields) {
            if (OpenableColumns.DISPLAY_NAME.equals(field)) row.add(file.getName());
            else if (OpenableColumns.SIZE.equals(field)) row.add(file.length());
            else row.add(null);
        }
        return result;
    }

    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri uri, String where, String[] args) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String where, String[] args) { throw new UnsupportedOperationException(); }
}
