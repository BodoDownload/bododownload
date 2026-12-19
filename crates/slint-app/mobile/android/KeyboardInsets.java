package com.bododownload.client.slint;

import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsAnimation;
import android.view.WindowManager;
import java.util.List;

// Android applies the destination insets before the first animation frame.
// Observe the content container, leaving Slint's decor and input views intact.
@android.annotation.TargetApi(30)
final class KeyboardInsets extends WindowInsetsAnimation.Callback {
    private static final int IME = WindowInsets.Type.ime();
    private final WindowManager windows;
    private WindowInsetsAnimation moving;
    private int lastBottom = -1;
    private float scale = 1;

    KeyboardInsets(View content) {
        super(DISPATCH_MODE_CONTINUE_ON_SUBTREE);
        windows = content.getContext().getSystemService(WindowManager.class);
        content.setWindowInsetsAnimationCallback(this);
        content.setOnApplyWindowInsetsListener((view, insets) -> {
            if (moving == null) report(insets.getInsets(IME).bottom);
            return view.onApplyWindowInsets(insets);
        });
        content.requestApplyInsets();
    }

    @Override public void onPrepare(WindowInsetsAnimation animation) {
        if ((animation.getTypeMask() & IME) != 0) {
            moving = animation;
            scale = 1;
        }
    }

    @Override public WindowInsetsAnimation.Bounds onStart(WindowInsetsAnimation animation,
            WindowInsetsAnimation.Bounds bounds) {
        if (animation == moving && lastBottom <= 0) {
            // On first use or after switching keyboard layouts, the animation
            // can still target the previous IME height. Keep the OS trajectory
            // but fit it to the current window, without a second animation.
            int target = measuredBottom();
            int upper = bounds.getUpperBound().bottom;
            if (target > 0 && upper > 0) scale = (float) target / upper;
        }
        return bounds;
    }

    @Override public WindowInsets onProgress(WindowInsets insets, List<WindowInsetsAnimation> running) {
        if (moving != null && running.contains(moving)) {
            report(Math.round(insets.getInsets(IME).bottom * scale));
        }
        return insets;
    }

    @Override public void onEnd(WindowInsetsAnimation animation) {
        if (animation != moving) return;
        moving = null;
        report(measuredBottom());
    }

    private int measuredBottom() {
        return windows.getCurrentWindowMetrics().getWindowInsets().getInsets(IME).bottom;
    }

    private void report(int bottom) {
        if (bottom != lastBottom && DownloadActivity.attached) {
            lastBottom = bottom;
            DownloadActivity.keyboardInset(bottom);
        }
    }
}
