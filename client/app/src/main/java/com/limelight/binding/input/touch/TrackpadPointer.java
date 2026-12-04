package com.limelight.binding.input.touch;

import android.os.SystemClock;
import android.view.Choreographer;
import android.view.View;

import com.limelight.nvstream.NvConnection;
import com.limelight.ui.DesktopViewport;
import com.limelight.ui.LocalCursorView;
import com.limelight.ui.VideoScaling;

/**
 * Where relative finger movement goes: to the host as mouse moves, or, in Local cursor mode, to a
 * pointer drawn on this device whose absolute position is sent to the host. Also runs fling
 * momentum on the UI thread's frame callbacks, only while a glide is in progress.
 */
public final class TrackpadPointer {
    private final NvConnection conn;
    private final View streamView;
    private final LocalCursorView cursorView;
    private final boolean absoluteMouseMode;
    private final PointerAcceleration acceleration;
    private final TouchMomentum momentum;
    private DesktopViewport viewport;
    private boolean touchLocalCursor;
    private boolean mouseLocalCursor;
    private boolean cursorShown;
    private boolean hostCursorHidden;
    private boolean systemCursorVisible;
    /** Minimum idle window before host 0x5542 positions snap the local cursor after local motion. */
    private static final long HOST_SYNC_IDLE_MS = 150;
    private static final long MAX_HOST_SYNC_IDLE_MS = 1000;
    private long hostSyncIdleMs = HOST_SYNC_IDLE_MS;
    private int referenceWidth = 1, referenceHeight = 1;
    private float cursorX, cursorY;
    private long lastLocalMoveMs = -HOST_SYNC_IDLE_MS;
    private boolean hasLocalMove;
    private boolean frameScheduled;

    private final Choreographer.FrameCallback momentumFrame = new Choreographer.FrameCallback() {
        @Override
        public void doFrame(long frameTimeNanos) {
            frameScheduled = false;
            boolean more = momentum.step(frameTimeNanos / 1_000_000L);
            int dx = momentum.stepX(), dy = momentum.stepY();
            if (dx != 0 || dy != 0) moveBy(dx, dy);
            if (more) scheduleFrame();
        }
    };

    public TrackpadPointer(NvConnection conn, View streamView, LocalCursorView cursorView, boolean absoluteMouseMode,
                           PointerAcceleration acceleration, TouchMomentum momentum) {
        this.conn = conn;
        this.streamView = streamView;
        this.cursorView = cursorView;
        this.absoluteMouseMode = absoluteMouseMode;
        this.acceleration = acceleration;
        this.momentum = momentum;
    }

    public void setViewport(DesktopViewport viewport) {
        this.viewport = viewport;
    }

    /** Null when acceleration is off. */
    public PointerAcceleration acceleration() {
        return acceleration;
    }

    public boolean hasMomentum() {
        return momentum != null;
    }

    /** Whether either touch or physical mouse local cursor rendering is active. */
    public boolean isLocalCursor() {
        return touchLocalCursor || mouseLocalCursor;
    }

    /** Whether touchscreen gestures drive the drawn local cursor. */
    public boolean isTouchLocalCursor() {
        return touchLocalCursor;
    }

    /** Whether a physical mouse or touchpad drives the drawn local cursor (nightjar#229). */
    public boolean isMouseLocalCursor() {
        return mouseLocalCursor;
    }

    public void setReferenceSize(int width, int height) {
        if (width <= 0 || height <= 0) return;
        if (width != referenceWidth || height != referenceHeight) {
            cursorX = cursorX / referenceWidth * width;
            cursorY = cursorY / referenceHeight * height;
            referenceWidth = width;
            referenceHeight = height;
        }
    }

    /** Turns touchscreen Local cursor mode on or off; the pointer starts at the centre of the stream. */
    public void setLocalCursor(boolean enabled) {
        stopMomentum();
        boolean wasActive = isLocalCursor();
        touchLocalCursor = enabled;
        onLocalCursorModeChanged(wasActive);
    }

    /** Turns physical mouse Local cursor rendering on or off independently of touchscreen mode (nightjar#229). */
    public void setMouseLocalCursor(boolean enabled) {
        boolean wasActive = isLocalCursor();
        mouseLocalCursor = enabled;
        onLocalCursorModeChanged(wasActive);
    }

    private void onLocalCursorModeChanged(boolean wasActive) {
        boolean active = isLocalCursor();
        if (active && !wasActive) {
            cursorX = referenceWidth / 2f;
            cursorY = referenceHeight / 2f;
            hasLocalMove = false;
        }
        setCursorShown(active);
    }

    /** Hides the drawn pointer (for example in picture-in-picture) without leaving the mode. */
    public void setCursorShown(boolean shown) {
        cursorShown = shown && isLocalCursor();
        if (cursorView == null) return;
        cursorView.setVisibility(cursorShown && !hostCursorHidden && !systemCursorVisible ? View.VISIBLE : View.GONE);
        if (cursorShown && !hostCursorHidden && !systemCursorVisible) syncCursor();
    }

    /** The host hid its cursor (host cursor shapes): draw nothing until it shows one again. */
    public void setHostCursorHidden(boolean hidden) {
        hostCursorHidden = hidden;
        setCursorShown(cursorShown);
    }

    /** Android's own system cursor or an overlay keyboard is visible: avoid showing two cursors. */
    public void setSystemCursorVisible(boolean visible) {
        systemCursorVisible = visible;
        setCursorShown(cursorShown);
    }

    /** Scales the 0x5542 host-position settle window with stream RTT so WAN links do not rubber-band. */
    public void setHostSyncRttMs(long rttMs) {
        hostSyncIdleMs = rttMs >= 0
                ? Math.max(HOST_SYNC_IDLE_MS, Math.min(MAX_HOST_SYNC_IDLE_MS, rttMs + 100L))
                : HOST_SYNC_IDLE_MS;
    }

    /** Zoom of the desktop view, so the drawn pointer can follow the finger one to one. */
    public float zoomScale() {
        return viewport != null ? viewport.scale() : 1;
    }

    /** A new gesture's first finger landed. */
    public void touchDown() {
        stopMomentum();
        if (acceleration != null) acceleration.reset();
        if (touchLocalCursor) {
            lastLocalMoveMs = SystemClock.uptimeMillis();
            hasLocalMove = true;
            // The host pointer may have been moved by a mouse or the host itself since.
            sendCursorPosition();
        }
    }

    /**
     * Syncs the drawn pointer to an authoritative host cursor position (0x5542, normalized
     * 0..65535) when the user is not actively moving or flinging the local cursor.
     */
    public void syncHostPosition(boolean visible, int xNorm, int yNorm) {
        if (!isLocalCursor() || !visible || isGliding()) return;
        if (hasLocalMove && SystemClock.uptimeMillis() - lastLocalMoveMs < hostSyncIdleMs) return;
        float clampedX = Math.max(0, Math.min(65535, xNorm)) / 65535f;
        float clampedY = Math.max(0, Math.min(65535, yNorm)) / 65535f;
        cursorX = clampedX * Math.max(0, referenceWidth - 1);
        cursorY = clampedY * Math.max(0, referenceHeight - 1);
        syncCursor();
    }

    public void moveBy(int dx, int dy) {
        if (touchLocalCursor) {
            moveLocalClamped(dx, dy);
        } else if (absoluteMouseMode && referenceWidth > 1 && referenceHeight > 1) {
            conn.sendMouseMoveAsMousePosition((short) dx, (short) dy, (short) referenceWidth, (short) referenceHeight);
        } else {
            conn.sendMouseMove((short) dx, (short) dy);
        }
    }

    /**
     * Physical USB/Bluetooth mouse or touchpad relative motion (nightjar#229). When the PC cursor
     * is visible, moves the drawn local cursor at display refresh rate and sends its clamped stream
     * position; when the host hid the cursor (FPS camera look), sends raw relative deltas unclamped.
     */
    public void moveMouseBy(int dx, int dy) {
        stopMomentum();
        if (mouseLocalCursor && !hostCursorHidden) {
            moveLocalClamped(dx, dy);
        } else if (!mouseLocalCursor && absoluteMouseMode && referenceWidth > 1 && referenceHeight > 1) {
            conn.sendMouseMoveAsMousePosition((short) dx, (short) dy, (short) referenceWidth, (short) referenceHeight);
        } else {
            conn.sendMouseMove((short) dx, (short) dy);
        }
    }

    /** Physical mouse absolute hover/pointer position when pointer capture is unavailable (nightjar#229). */
    public void moveMouseTo(float viewX, float viewY, int viewWidth, int viewHeight) {
        if (viewWidth <= 0 || viewHeight <= 0) return;
        stopMomentum();
        float clampedX = Math.max(0f, Math.min(viewX, viewWidth));
        float clampedY = Math.max(0f, Math.min(viewY, viewHeight));
        if (mouseLocalCursor && !hostCursorHidden) {
            lastLocalMoveMs = SystemClock.uptimeMillis();
            hasLocalMove = true;
            cursorX = (clampedX / viewWidth) * Math.max(0, referenceWidth - 1);
            cursorY = (clampedY / viewHeight) * Math.max(0, referenceHeight - 1);
            sendCursorPosition();
            syncCursor();
        } else {
            conn.sendMousePosition((short) clampedX, (short) clampedY, (short) viewWidth, (short) viewHeight);
        }
    }

    private void moveLocalClamped(int dx, int dy) {
        lastLocalMoveMs = SystemClock.uptimeMillis();
        hasLocalMove = true;
        cursorX = Math.max(0, Math.min(referenceWidth - 1, cursorX + dx));
        cursorY = Math.max(0, Math.min(referenceHeight - 1, cursorY + dy));
        sendCursorPosition();
        syncCursor();
    }

    public void track(int dx, int dy, long timeMs) {
        if (momentum != null) momentum.track(dx, dy, timeMs);
    }

    /** The finger that moved the pointer lifted at timeMs after a plain move. */
    public void release(long timeMs) {
        if (momentum != null && momentum.release(timeMs)) scheduleFrame();
    }

    public void stopMomentum() {
        if (momentum != null) momentum.stop();
        if (frameScheduled) {
            frameScheduled = false;
            Choreographer.getInstance().removeFrameCallback(momentumFrame);
        }
    }

    public boolean isGliding() {
        return momentum != null && momentum.isActive();
    }

    /** Places the drawn pointer over the stream pixel it points at, including desktop zoom and pan. */
    public void syncCursor() {
        if (!cursorShown || cursorView == null) return;
        float scale = 1, panX = 0, panY = 0;
        if (viewport != null) {
            scale = viewport.scale();
            panX = viewport.x();
            panY = viewport.y();
        }
        // The stream view is the video's rectangle in every scaling mode, so this holds for all of them.
        float x = VideoScaling.toScreen(cursorX, referenceWidth, streamView.getX(), streamView.getWidth(), scale, panX);
        float y = VideoScaling.toScreen(cursorY, referenceHeight, streamView.getY(), streamView.getHeight(), scale, panY);
        cursorView.moveTo(x, y);
    }

    float cursorX() {
        return cursorX;
    }

    float cursorY() {
        return cursorY;
    }

    private void sendCursorPosition() {
        conn.sendMousePosition((short) cursorX, (short) cursorY, (short) referenceWidth, (short) referenceHeight);
    }

    private void scheduleFrame() {
        if (frameScheduled) return;
        frameScheduled = true;
        Choreographer.getInstance().postFrameCallback(momentumFrame);
    }
}
