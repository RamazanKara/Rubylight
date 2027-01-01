/** Stream diagnostics. The session owns the timing data even when the menu is closed. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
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
    private final boolean connected;
    private final int spacing;
    private WeakReference<LinearLayout> card = new WeakReference<>(null);
    private TextView clock;
    private WeakReference<MaterialButton> primary = new WeakReference<>(null);
    private String previous;
    private volatile boolean closed;
    private WeakReference<ControlCenterPage> page = new WeakReference<>(null);
    private File shared;
    private final android.os.Handler expiry = new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable expireShare = this::revoke;

    static Uri uri(Context context, File file) {
        return FileProvider.getUriForFile(context, context.getPackageName() + ".reports", file);
    }

    private static void remove(Context context, File file) {
        try {
            context.revokeUriPermission(uri(context, file), Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (IllegalArgumentException | SecurityException ignored) {
            // No provider grant remains. Delete the private file in either case.
        }
        file.delete();
    }

    public static void onAppStart(Context context) {
        new Thread(() -> {
            File[] files = new File(context.getCacheDir(), "reports/timing").listFiles();
            if (files != null) for (File file : files) remove(context, file);
        }, "timing-cleanup").start();
    }

    private void revoke() {
        expiry.removeCallbacks(expireShare);
        File file = shared;
        shared = null;
        if (file == null) return;
        Context context = activity.getApplicationContext();
        new Thread(() -> remove(context, file), "timing-revoke").start();
    }

    static boolean canSave(Json.Obj view) {
        if (view == null) return false;
        String phase = view.optString("phase");
        return "ready".equals(phase) || ("waiting".equals(phase) && view.optBoolean("failed"));
    }

    TimingReport(Activity activity, boolean television) {
        this(activity, television, false);
    }

    private TimingReport(Activity activity, boolean television, boolean connected) {
        this.activity = activity;
        cache = new File(activity.getCacheDir(), "reports/timing");
        tv = television;
        this.connected = connected;
        spacing = ActionSheetRows.spacing(activity);
    }

    public TimingReport(Activity activity, NativeApiClient client) {
        this(activity, ControlCenterCards.television(activity), true);
        new Thread(() -> {
            if (closed) return;
            NightjarSessionJni.onTimingGeneration(NightjarSessionJni.timingGeneration());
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

    public void onBackground() {
        if (connected && !closed) NightjarSessionJni.timingReport("background", null);
    }

    public void close() {
        closed = true;
        if (connected) NightjarSessionJni.timingReport("end", null);
        revoke();
        card.clear();
        clock = null;
    }

    MaterialButton show(ControlCenterPage page) {
        return show(page, NightjarSessionJni.timingReport("view", null));
    }

    MaterialButton show(ControlCenterPage page, String state) {
        this.page = new WeakReference<>(page);
        card = new WeakReference<>(page.addGroup());
        previous = null;
        primary.clear();
        refresh(state);
        return primary.get();
    }

    /** Called with the existing stream health sample. No additional network poll. */
    public void tick() {
        if (closed || activity.isFinishing()) return;
        String state = NightjarSessionJni.timingReport("view", null);
        Json.Obj snapshot = state == null ? null : Json.parseObject(state);
        if (shared != null && !canSave(snapshot)) revoke();
        String raw = NightjarSessionJni.timingReport("event", null);
        if (raw != null) {
            Json.Obj event = Json.parseObject(raw);
            switch (event.optString("event")) {
                case "share":
                    if (canSave(snapshot)) {
                        share(new File(event.optString("file")), snapshot.optInt("remaining", 0));
                    }
                    break;
                case "consent": notice(R.string.timing_consent); break;
                case "recording": notice(R.string.timing_notice); break;
                default: notice(R.string.timing_failed);
            }
        }
        LinearLayout group = card.get();
        if (group != null && group.isAttachedToWindow()) refresh(state);
        else { clock = null; card.clear(); }
    }

    private void notice(int message) {
        Toast.makeText(activity, message, Toast.LENGTH_LONG).show();
    }

    private void share(File file, int remaining) {
        revoke();
        shared = file;
        expiry.postDelayed(expireShare, Math.max(0, remaining));
        try {
            Uri uri = uri(activity, file);
            Intent send = new Intent(Intent.ACTION_SEND).setType("application/zip")
                    .putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            activity.startActivity(Intent.createChooser(send, activity.getText(R.string.timing_share)));
        } catch (RuntimeException unavailable) {
            notice(R.string.timing_failed);
        }
    }

    private void press(String command) {
        NightjarSessionJni.timingReport(command, cache.getAbsolutePath());
        if ("discard".equals(command)) revoke();
    }

    private void primary(LinearLayout group, int label, int icon, String command) {
        MaterialButton button = ActionSheetRows.addPrimary(activity, group, activity.getText(label), spacing);
        primary = new WeakReference<>(button);
        button.setSingleLine(false);
        button.setIconResource(icon);
        button.setOnClickListener(v -> press(command));
    }

    private void secondary(LinearLayout group, int label, int icon, String command) {
        MaterialButton button = ActionSheetRows.addAction(activity, group, icon, activity.getText(label), spacing, tv);
        if (primary.get() == null) primary = new WeakReference<>(button);
        button.setOnClickListener(v -> press(command));
    }

    private TextView note(LinearLayout group, int label) {
        return ActionSheetRows.addNote(activity, group, activity.getText(label), false, spacing);
    }

    private static String time(int ms) {
        return String.format(Locale.ROOT, "%02d:%02d", ms / 60000, ms / 1000 % 60);
    }

    void refresh(String raw) {
        LinearLayout group = card.get();
        if (group == null) return;
        if (raw == null) raw = "{}";
        Json.Obj view = Json.parseObject(raw);
        String phase = view.optString("phase");
        boolean local = view.optBoolean("local");
        boolean gone = view.optBoolean("gone");
        boolean start = view.optBoolean("can_start");
        boolean hide = !gone && !local && (phase.isEmpty() || ("idle".equals(phase) && !start));
        group.setVisibility(hide ? View.GONE : View.VISIBLE);
        if (group.getVisibility() == View.GONE) {
            group.removeAllViews();
            primary.clear();
            previous = null;
            clock = null;
            return;
        }
        boolean consent = start && !local && view.isNull("consent");
        boolean saving = view.optBoolean("saving");
        boolean failed = view.optBoolean("failed");
        boolean solo = view.optBoolean("host_only");
        String state = phase + gone + start + view.optInt("partial", 0) + consent + saving + failed + solo + local + view.optBoolean("consent");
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
        primary.clear();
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
        if (gone) note(group, R.string.timing_gone);
        if (local && (tv || !start)) { note(group, R.string.timing_upgrade); return; }
        int ends = local ? R.string.timing_device : view.optBoolean("consent") && view.optInt("partial", 0) != 3
                ? R.string.timing_both : R.string.timing_pc;
        if ("ready".equals(phase) || "recording".equals(phase)) {
            clock = ActionSheetRows.addNote(activity, group, timer, false, spacing);
            clock.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_NONE);
        }
        switch (phase) {
            case "": case "idle":
                if (!start) break;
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
                int partial = view.optInt("partial", 0);
                if (partial != 0) note(group, partial <= 3 ? R.string.timing_none : R.string.timing_missing);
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
                if (solo && !saving) {
                    if (failed) secondary(group, R.string.timing_solo, R.drawable.ic_check, "host_only");
                    else primary(group, R.string.timing_solo, R.drawable.ic_check, "host_only");
                }
                break;
            case "failed":
                primary(group, R.string.timing_retry, R.drawable.ic_play, "retry");
                break;
        }
        if (!saving && ("ready".equals(phase) || "waiting".equals(phase) || "failed".equals(phase))) {
            secondary(group, R.string.timing_discard, R.drawable.ic_delete, "discard");
        }
        MaterialButton first = primary.get();
        if (first != null && page.get() != null) page.get().setFirstAction(first);
        // Keep a deliberate focus target through the short preparing state.
        group.setFocusable(first == null);
        if (focused) (first == null ? group : first).requestFocus();
    }
}
