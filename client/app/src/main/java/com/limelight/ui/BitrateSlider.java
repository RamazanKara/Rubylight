package com.limelight.ui;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;
import android.view.KeyEvent;
import android.view.View;
import android.widget.EditText;

import com.google.android.material.slider.Slider;

import java.math.BigDecimal;

/**
 * The bitrate slider in the stream menu's bitrate dialogs, ported from Moonlight V+
 * (qiin2333/moonlight-android, {@code gamemenu/BitrateCardController.kt}) like the desktop's:
 * V+'s piecewise scale from 500 kbps to 800 Mbps, fine steps where a few Mbps matter and coarse
 * ones above. Each step writes the dialog's bitrate field; the dialog's own OK path sends it, at
 * once when a drag ends and {@link #SETTLE_MS} after the last D-pad or key step.
 */
public final class BitrateSlider {
    static final int MIN_KBPS = 500;
    static final int MAX_KBPS = 800_000;
    // Each segment's top and step, in kbps.
    private static final int[][] SEGMENTS = {
            {5_000, 500}, {20_000, 1_000}, {50_000, 2_000}, {100_000, 5_000},
            {200_000, 10_000}, {400_000, 50_000}, {800_000, 100_000}};
    static final long SETTLE_MS = 450;
    public static final int MAX_PROGRESS = positions();

    private BitrateSlider() {
    }

    private static int positions() {
        int at = 0, from = MIN_KBPS;
        for (int[] segment : SEGMENTS) {
            at += (segment[0] - from) / segment[1];
            from = segment[0];
        }
        return at;
    }

    /** The bitrate at a slider position. */
    public static int kbps(int progress) {
        int at = 0, from = MIN_KBPS;
        progress = Math.max(0, Math.min(MAX_PROGRESS, progress));
        for (int[] segment : SEGMENTS) {
            int steps = (segment[0] - from) / segment[1];
            if (progress <= at + steps) return from + (progress - at) * segment[1];
            at += steps;
            from = segment[0];
        }
        return MAX_KBPS;
    }

    /** The nearest slider position to a bitrate. */
    public static int progress(int kbps) {
        kbps = Math.max(MIN_KBPS, Math.min(MAX_KBPS, kbps));
        int at = 0, from = MIN_KBPS;
        for (int[] segment : SEGMENTS) {
            if (kbps <= segment[0]) return at + Math.round((kbps - from) / (float) segment[1]);
            at += (segment[0] - from) / segment[1];
            from = segment[0];
        }
        return MAX_PROGRESS;
    }

    /** The bitrate as the dialogs' fields take it, in Mbps. */
    static String mbpsText(int kbps) {
        return BigDecimal.valueOf(kbps, 3).stripTrailingZeros().toPlainString();
    }

    /** A modal dialog slider at {@code kbps} that syncs {@code field} without auto-submitting; the user confirms with OK or Cancel. */
    public static StepSlider create(Context context, EditText field, int kbps) {
        StepSlider bar = new StepSlider(context);
        bar.setMax(MAX_PROGRESS);
        bar.setPosition(progress(kbps));
        bar.setKeyStep(1);
        String mbps = context.getString(com.limelight.R.string.suffix_seekbar_bitrate_mbps);
        bar.setPositionText(progress -> mbpsText(kbps(progress)) + " " + mbps);
        bar.setOnPositionChangeListener((slider, progress) -> field.setText(mbpsText(kbps(progress))));
        return bar;
    }

    /** A modal dialog slider at {@code kbps} that syncs {@code field}; {@code commit} is intentionally ignored so modal dialogs wait for OK. */
    public static StepSlider create(Context context, EditText field, int kbps, Runnable commit) {
        return create(context, field, kbps);
    }

    /**
     * A slider at {@code kbps} in the stream menu itself: {@code shown} hears each step in the text the menu shows, and
     * {@code commit} the bitrate once it settles. A rate {@code commit} could not send snaps the slider back to the one it answers.
     */
    public static StepSlider inline(Context context, int kbps, java.util.function.Consumer<String> shown, java.util.function.IntUnaryOperator commit) {
        StepSlider bar = new StepSlider(context);
        bar.setMax(MAX_PROGRESS);
        bar.setPosition(progress(kbps));
        bar.setKeyStep(1);
        bar.setPositionText(progress -> text(context, kbps(progress)));
        Settle settle = new Settle(chosen -> shown.accept(text(context, chosen)), () -> {
            int chosen = kbps(bar.getPosition());
            int applied = commit.applyAsInt(chosen);
            if (applied != chosen) {
                bar.setPosition(progress(applied));
                shown.accept(text(context, applied));
            }
        }, new Handler(Looper.getMainLooper()));
        bar.setOnPositionChangeListener(settle);
        bar.addOnSliderTouchListener(settle);
        return bar;
    }

    /**
     * Moves a bitrate slider for the app (the stream's number changed), dropping a settle still waiting for the
     * player's last move: only a position the player set is ever sent.
     */
    public static void moveTo(StepSlider bar, int kbps) {
        if (bar.positionChangeListener() instanceof Settle settle) settle.cancel();
        bar.setPosition(progress(kbps));
    }

    /** A bitrate as the menu shows it, {@code 80 Mbps}. */
    public static String text(Context context, int kbps) {
        return mbpsText(kbps) + " " + context.getString(com.limelight.R.string.suffix_seekbar_bitrate_mbps);
    }

    /**
     * D-pad Up and Down on a one-line number field move the focus to the row above or below, like on
     * the slider, rather than first moving the text cursor to an end of the field (nightjar #65).
     */
    public static void moveFocusOnUpDown(EditText field) {
        field.setOnKeyListener((view, keyCode, event) -> {
            if ((keyCode != KeyEvent.KEYCODE_DPAD_UP && keyCode != KeyEvent.KEYCODE_DPAD_DOWN) ||
                    !event.hasNoModifiers()) return false;
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                View next = keyCode == KeyEvent.KEYCODE_DPAD_UP ? view.focusSearch(View.FOCUS_UP) :
                        view.focusSearch(View.FOCUS_DOWN);
                if (next != null) next.requestFocus();
            }
            return true;
        });
    }

    static final class Settle implements StepSlider.OnPositionChangeListener, Slider.OnSliderTouchListener {
        private final java.util.function.IntConsumer chosen;
        private final Handler handler;
        private final Runnable settled;
        private boolean tracking, pending;

        Settle(EditText field, Runnable commit, Handler handler) {
            this(kbps -> field.setText(mbpsText(kbps)), commit, handler);
        }

        Settle(java.util.function.IntConsumer chosen, Runnable commit, Handler handler) {
            this.chosen = chosen;
            this.handler = handler;
            this.settled = () -> {
                if (!pending) return;
                pending = false;
                commit.run();
            };
        }

        // The app moved the slider: a settle still waiting is dropped.
        void cancel() {
            pending = false;
            handler.removeCallbacks(settled);
        }

        // Only the user's own changes arrive here.
        @Override
        public void onPositionChanged(StepSlider bar, int progress) {
            chosen.accept(kbps(progress));
            pending = true;
            handler.removeCallbacks(settled);
            if (!tracking) handler.postDelayed(settled, SETTLE_MS);
        }

        @Override
        public void onStartTrackingTouch(Slider bar) {
            tracking = true;
            handler.removeCallbacks(settled);
        }

        @Override
        public void onStopTrackingTouch(Slider bar) {
            tracking = false;
            handler.removeCallbacks(settled);
            settled.run();
        }
    }
}
