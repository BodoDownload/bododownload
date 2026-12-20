package com.bododownload.client.slint;

import android.content.res.Configuration;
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
    private final View content;
    private boolean shown;
    private int transition;
    private WindowInsetsAnimation moving;
    private int lastBottom = -1;
    private float scale = 1;

    KeyboardInsets(View content) {
        super(DISPATCH_MODE_CONTINUE_ON_SUBTREE);
        this.content = content;
        windows = content.getContext().getSystemService(WindowManager.class);
        content.setWindowInsetsAnimationCallback(this);
        content.setOnApplyWindowInsetsListener((view, insets) -> {
            if (moving == null) settle(insets);
            return view.onApplyWindowInsets(insets);
        });
        content.requestApplyInsets();
    }

    @Override public void onPrepare(WindowInsetsAnimation animation) {
        if ((animation.getTypeMask() & IME) != 0) {
            transition++;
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
            int target = windowInsets().getInsets(IME).bottom;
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
        // Slint transfers focus with a hide + show on the same native editor.
        // Android ends the interrupted hide before preparing the new animation.
        // The window metrics at this point still describe the cancelled target.
        if (animation.getFraction() < 1f) return;
        settle(windowInsets());
    }

    private WindowInsets windowInsets() {
        return windows.getCurrentWindowMetrics().getWindowInsets();
    }

    private void settle(WindowInsets insets) {
        report(insets.getInsets(IME).bottom);
        boolean dismissed = shown && !insets.isVisible(IME);
        shown = insets.isVisible(IME);
        // A dismissed IME can leave Slint's editor focused. On return both
        // Android and Slint may then request the keyboard again.
        if (!dismissed) return;
        int ended = transition;
        content.postOnAnimation(() -> {
            if (ended != transition || moving != null || shown || !content.hasWindowFocus()
                    || !DownloadActivity.attached || windowInsets().isVisible(IME)
                    || content.getResources().getConfiguration().keyboard != Configuration.KEYBOARD_NOKEYS) return;
            View editor = content.findFocus();
            if (editor != null && editor.onCheckIsTextEditor()) {
                DownloadActivity.event("keyboard-dismissed", "");
            }
        });
    }

    private void report(int bottom) {
        if (bottom != lastBottom && DownloadActivity.attached) {
            lastBottom = bottom;
            DownloadActivity.keyboardInset(bottom);
        }
    }
}
