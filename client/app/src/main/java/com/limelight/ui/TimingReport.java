/** Stream diagnostics. The session owns the timing data even when the menu is closed. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.core.content.FileProvider;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarSessionJni;

import java.io.File;
import java.lang.ref.WeakReference;
import java.util.Locale;

public final class TimingReport {
    private final Activity activity;
    private final File cache;
    private final boolean tv;
    private final int spacing;
    private WeakReference<LinearLayout> card = new WeakReference<>(null);
    private TextView clock;
    private WeakReference<MaterialButton> primary = new WeakReference<>(null);
    private String previous;
    private boolean closed;

    public TimingReport(Activity activity, NativeApiClient client) {
        this.activity = activity;
        cache = new File(activity.getCacheDir(), "reports/timing");
        tv = ControlCenterCards.television(activity);
        spacing = ActionSheetRows.spacing(activity);
        new Thread(() -> {
            File[] files = cache.listFiles();
            if (files != null) for (File file : files) {
                if (file.lastModified() < System.currentTimeMillis() - 1800000L) file.delete();
            }
            if (client == null) {
                NightjarSessionJni.timingReport("local", null);
                return;
            }
            try {
                client.callJson("timing.connect", "{}");
            } catch (NativeApiException ignored) {
                // A failed discovery never changes the stream.
            }
        }, "timing-connect").start();
    }

    public void close() {
        closed = true;
        card.clear();
        clock = null;
    }

    MaterialButton show(ControlCenterPage page) {
        card = new WeakReference<>(page.addGroup());
        previous = null;
        primary.clear();
        refresh();
        return primary.get();
    }

    /** Called with the existing stream health sample. No additional network poll. */
    public void tick() {
        if (closed || activity.isFinishing()) return;
        String raw = NightjarSessionJni.timingReport("event", null);
        if (raw != null) {
            Json.Obj event = Json.parseObject(raw);
            switch (event.optString("event")) {
                case "share": share(new File(event.optString("file"))); break;
                case "consent": notice(R.string.timing_consent); break;
                case "recording": notice(R.string.timing_notice); break;
                default: notice(R.string.timing_failed);
            }
        }
        LinearLayout group = card.get();
        if (group != null && group.isAttachedToWindow()) refresh();
        else { clock = null; card.clear(); }
    }

    private void notice(int message) {
        Toast.makeText(activity, message, Toast.LENGTH_LONG).show();
    }

    private void share(File file) {
        try {
            Uri uri = FileProvider.getUriForFile(activity, activity.getPackageName() + ".reports", file);
            Intent send = new Intent(Intent.ACTION_SEND).setType("application/zip")
                    .putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            activity.startActivity(Intent.createChooser(send, activity.getText(R.string.timing_share)));
        } catch (RuntimeException unavailable) {
            notice(R.string.timing_failed);
        }
    }

    private void press(String command) {
        NightjarSessionJni.timingReport(command, cache.getAbsolutePath());
        if ("discard".equals(command)) {
            new Thread(() -> {
                File[] files = cache.listFiles();
                if (files != null) for (File file : files) file.delete();
            }, "timing-discard").start();
        }
    }

    private void primary(LinearLayout group, int label, int icon, String command) {
        MaterialButton button = ActionSheetRows.addPrimary(activity, group, activity.getText(label), spacing);
        primary = new WeakReference<>(button);
        button.setSingleLine(false);
        button.setIconResource(icon);
        button.setOnClickListener(v -> press(command));
    }

    private void secondary(LinearLayout group, int label, int icon, String command) {
        ActionSheetRows.addAction(activity, group, icon, activity.getText(label), spacing, tv)
                .setOnClickListener(v -> press(command));
    }

    private TextView note(LinearLayout group, int label) {
        return ActionSheetRows.addNote(activity, group, activity.getText(label), false, spacing);
    }

    private static String time(int ms) {
        return String.format(Locale.ROOT, "%02d:%02d", ms / 60000, ms / 1000 % 60);
    }

    private void refresh() {
        LinearLayout group = card.get();
        String raw = NightjarSessionJni.timingReport("view", null);
        if (raw == null || group == null) return;
        Json.Obj view = Json.parseObject(raw);
        String phase = view.optString("phase");
        boolean local = view.optBoolean("local");
        if (phase.isEmpty() && !local) {
            group.removeAllViews();
            previous = null;
            clock = null;
            return;
        }
        boolean consent = !local && view.isNull("consent");
        boolean saving = view.optBoolean("saving");
        boolean failed = view.optBoolean("failed");
        boolean solo = view.optBoolean("host_only");
        String state = phase + consent + saving + failed + solo + local + view.optBoolean("consent");
        int elapsedMs = view.optInt("elapsed", 0);
        String elapsed = time("ready".equals(phase) ? Math.min(120000, elapsedMs) : elapsedMs);
        int minutes = view.optInt("remaining", 0) / 60000;
        String timer = !"ready".equals(phase) ? elapsed : minutes < 2
                ? activity.getString(R.string.timing_removed)
                : activity.getString(R.string.timing_kept, minutes);
        if (state.equals(previous)) {
            if (clock != null) clock.setText(timer);
            return;
        }
        previous = state;
        boolean focused = group.hasFocus();
        group.removeAllViews();
        clock = null;
        int title;
        switch (phase) {
            case "recording": title = R.string.timing_recording; break;
            case "ready": title = R.string.timing_ready; break;
            case "waiting": title = R.string.timing_waiting; break;
            case "draining": case "preparing": title = R.string.timing_preparing; break;
            case "failed": title = R.string.timing_failed; break;
            default: title = R.string.timing_title;
        }
        TextView heading = ActionSheetRows.addSection(activity, group, title, spacing, false);
        heading.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        heading.setCompoundDrawablesRelativeWithIntrinsicBounds("ready".equals(phase)
                ? R.drawable.ic_check : R.drawable.ic_chart, 0, 0, 0);
        heading.setCompoundDrawablePadding(spacing);
        if (failed) note(group, R.string.timing_failed);
        if (local && tv) { note(group, R.string.timing_upgrade); return; }
        int ends = local ? R.string.timing_device : view.optBoolean("consent") && view.optInt("partial", 0) != 3
                ? R.string.timing_both : R.string.timing_pc;
        if ("ready".equals(phase) || "recording".equals(phase)) {
            clock = ActionSheetRows.addNote(activity, group, timer, false, spacing);
            clock.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_NONE);
        }
        switch (phase) {
            case "": case "idle":
                note(group, local ? R.string.timing_device : R.string.timing_location);
                note(group, R.string.timing_privacy);
                primary(group, R.string.timing_start, R.drawable.ic_play, "start");
                break;
            case "recording":
                if (consent) {
                    note(group, R.string.timing_consent);
                    note(group, R.string.timing_privacy);
                    primary(group, R.string.timing_include, R.drawable.ic_check, "include");
                    secondary(group, R.string.timing_pc, R.drawable.ic_close, "decline");
                    secondary(group, R.string.timing_stop, R.drawable.ic_stop, "stop");
                } else {
                    note(group, ends);
                    note(group, R.string.timing_play);
                    primary(group, R.string.timing_stop, R.drawable.ic_stop, "stop");
                }
                break;
            case "ready":
                if (!local && !tv) note(group, R.string.timing_saved);
                ActionSheetRows.addNote(activity, group, String.format(Locale.getDefault(),
                        "stream-timing.zip · %s · %s · %.1f MiB", activity.getText(ends),
                        elapsed, view.optInt("bytes", 0) / 1048576.0), false, spacing);
                if (view.optInt("partial", 0) != 0) note(group, R.string.timing_missing);
                if (tv) note(group, R.string.timing_tv);
                else if (saving) note(group, R.string.timing_preparing);
                else {
                    primary(group, R.string.timing_share, R.drawable.ic_share, "download");
                    note(group, R.string.timing_phone);
                }
                break;
            case "waiting":
                if (failed && !saving) {
                    primary(group, R.string.timing_retry, R.drawable.ic_play, "retry");
                    if (!tv) secondary(group, R.string.timing_device, R.drawable.ic_share, "download");
                }
                if (solo && !saving) secondary(group, R.string.timing_solo, R.drawable.ic_check, "host_only");
                break;
            case "failed":
                primary(group, R.string.timing_retry, R.drawable.ic_play, "retry");
                break;
        }
        if (!saving && ("ready".equals(phase) || "waiting".equals(phase) || "failed".equals(phase))) {
            secondary(group, R.string.timing_discard, R.drawable.ic_delete, "discard");
        }
        if (focused) group.requestFocus();
    }
}
