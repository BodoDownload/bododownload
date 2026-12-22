package com.bododownload.client.slint;

import android.app.Activity;
import android.content.Intent;
import android.graphics.ImageFormat;
import android.hardware.camera2.*;
import android.media.Image;
import android.media.ImageReader;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Size;
import android.view.*;
import android.widget.Button;
import android.widget.FrameLayout;
import java.nio.ByteBuffer;
import java.util.Arrays;

// Keep camera access scoped to this non-exported activity. Only a decoded
// string crosses back into the UI. The preview and frames never leave memory.
public final class ScanActivity extends Activity implements SurfaceHolder.Callback {
    private final HandlerThread thread = new HandlerThread("pairing-camera");
    private Handler worker;
    private Size size;
    private String cameraId;
    private CameraDevice camera;
    private ImageReader images;
    private boolean active;
    private boolean complete;
    private long lastFrame;

    private static native String decode(ByteBuffer plane, int width, int height, int stride);

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        // Android can restore only this screen after it ended the process. The
        // window behind it loads the native library and receives the code.
        if (!DownloadActivity.attached) {
            setResult(RESULT_CANCELED);
            finish();
            return;
        }
        thread.start();
        worker = new Handler(thread.getLooper());
        FrameLayout root = new FrameLayout(this);
        SurfaceView preview = new SurfaceView(this);
        try {
            CameraManager manager = getSystemService(CameraManager.class);

            for (String id : manager.getCameraIdList()) {
                cameraId = id;
                Integer lens = manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING);
                if (lens != null && lens == CameraCharacteristics.LENS_FACING_BACK) break;
            }
            if (cameraId == null) { finishScan(""); return; }
            Size[] sizes = manager.getCameraCharacteristics(cameraId)
                .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                .getOutputSizes(ImageFormat.YUV_420_888);
            Size[] previews = manager.getCameraCharacteristics(cameraId)
                .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                .getOutputSizes(SurfaceHolder.class);
            for (Size choice : sizes) {
                if (Arrays.asList(previews).contains(choice) && choice.getWidth() <= 1280 && choice.getHeight() <= 960 &&
                    (size == null || size.getWidth() < choice.getWidth())) size = choice;
            }
            if (size == null) { finishScan(""); return; }
            Integer rotation = manager.getCameraCharacteristics(cameraId)
                .get(CameraCharacteristics.SENSOR_ORIENTATION);
            boolean portrait = rotation != null && rotation % 180 != 0;
            int w = portrait ? size.getHeight() : size.getWidth();
            int h = portrait ? size.getWidth() : size.getHeight();
            preview.getHolder().setFixedSize(size.getWidth(), size.getHeight());
            preview.getHolder().addCallback(this);
            root.setBackgroundColor(android.graphics.Color.BLACK);
            root.addView(preview, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
            root.addOnLayoutChangeListener((view, l, t, r, b, ol, ot, or, ob) -> {
                float scale = Math.min((float)(r-l)/w, (float)(b-t)/h);
                FrameLayout.LayoutParams layout = (FrameLayout.LayoutParams)preview.getLayoutParams();
                int width = Math.round(scale*w), height = Math.round(scale*h);
                if (layout.width == width && layout.height == height) return;
                layout.width = width;
                layout.height = height;
                preview.setLayoutParams(layout);
            });
        } catch (CameraAccessException | RuntimeException error) {
            finishScan("");
            return;
        }
        Button cancel = new Button(this);
        cancel.setText("Cancel");
        cancel.setOnClickListener(button -> finish());
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        params.bottomMargin = (int)(48 * getResources().getDisplayMetrics().density);
        root.addView(cancel, params);
        setContentView(root);
    }

    private void finishScan(String value) {
        runOnUiThread(() -> {
            if (isFinishing() || isDestroyed()) return;
            setResult(RESULT_OK, new Intent().putExtra("code", value));
            finish();
        });
    }

    private void closeCamera() {
        active = false;
        if (camera != null) camera.close();
        camera = null;
        if (images != null) images.close();
        images = null;
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        worker.post(() -> open(holder.getSurface()));
    }
    @Override public void surfaceChanged(SurfaceHolder holder, int format, int w, int h) {}
    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        worker.post(this::closeCamera);
    }
    @Override protected void onDestroy() {
        if (worker != null) worker.post(this::closeCamera);
        thread.quitSafely();
        super.onDestroy();
    }

    private void open(Surface preview) {
        active = true;
        try {
            CameraManager manager = getSystemService(CameraManager.class);
            images = ImageReader.newInstance(size.getWidth(), size.getHeight(), ImageFormat.YUV_420_888, 3);
            images.setOnImageAvailableListener(this::readFrame, worker);
            manager.openCamera(cameraId, new CameraDevice.StateCallback() {
                @Override public void onOpened(CameraDevice device) {
                    if (!active || !preview.isValid()) { device.close(); return; }
                    camera = device;
                    startPreview(preview);
                }
                @Override public void onDisconnected(CameraDevice device) {
                    device.close();
                    if (active) finishScan("");
                }
                @Override public void onError(CameraDevice device, int code) { onDisconnected(device); }
            }, worker);
        } catch (CameraAccessException | RuntimeException error) { finishScan(""); }
    }

    private void startPreview(Surface preview) {
        try {
            Surface output = images.getSurface();
            CaptureRequest.Builder request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
            request.addTarget(preview);
            request.addTarget(output);
            camera.createCaptureSession(Arrays.asList(preview, output), new CameraCaptureSession.StateCallback() {
                @Override public void onConfigured(CameraCaptureSession session) {
                    if (!active) return;
                    try { session.setRepeatingRequest(request.build(), null, worker); }
                    catch (CameraAccessException | RuntimeException error) { finishScan(""); }
                }
                @Override public void onConfigureFailed(CameraCaptureSession session) {
                    if (active) finishScan("");
                }
            }, worker);
        } catch (CameraAccessException | RuntimeException error) { finishScan(""); }
    }

    private void readFrame(ImageReader reader) {
        if (reader != images || !active) return;
        try (Image frame = reader.acquireLatestImage()) {
            if (frame == null || complete || frame.getTimestamp() - lastFrame < 150_000_000L) return;
            lastFrame = frame.getTimestamp();
            Image.Plane y = frame.getPlanes()[0];
            String code = decode(y.getBuffer(), frame.getWidth(), frame.getHeight(), y.getRowStride());
            if (code != null) {
                complete = true;
                finishScan(code);
            }
        }
    }
}
