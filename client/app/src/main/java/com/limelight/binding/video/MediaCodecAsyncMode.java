package com.limelight.binding.video;

import java.util.ArrayDeque;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaCodec.CodecException;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Debug;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;

/**
 * Event-driven asynchronous {@link MediaCodec.Callback} pipeline for API 30+,
 * inspired by Moonlight V+ and Punktfunk: eliminates synchronous
 * {@code dequeueInputBuffer}/{@code dequeueOutputBuffer} polling, removes
 * receive-thread input-wait stalls, avoids 50 ms shutdown/recovery waits, and
 * coalesces burst decoded outputs on a dedicated {@code URGENT_DISPLAY} callback
 * thread while preserving every Nightjar pacing, upscaling, HDR, and recovery
 * invariant.
 */
final class MediaCodecAsyncMode {
    static final String ASYNC_SWITCH = "async_codec";
    static final int INPUT_QUEUE_CAPACITY = 32;
    private static final int WAKE_SENTINEL = -1;
    private static final long STOP_JOIN_TIMEOUT_MS = 3_000L;

    private static final class PendingOutput {
        int index;
        long ptsUs;
        long outputNs;
        MediaFormat format;
    }

    private final MediaCodecDecoderRenderer r;
    private final Object lifecycleLock = new Object();

    private volatile boolean active;
    private volatile boolean modeCommitted;
    private volatile HandlerThread callbackThread;
    private volatile Handler callbackHandler;
    private volatile ArrayBlockingQueue<Integer> availableInputBuffers;
    private final AtomicInteger codecGeneration = new AtomicInteger();
    // Counts in-flight flush barriers posted to callbackHandler: any callback executing while > 0
    // was enqueued before MediaCodec.flush() and carries invalidated buffer indices.
    private final AtomicInteger pendingFlushCount = new AtomicInteger();

    // Accessed only on callbackThread.
    private final ArrayDeque<PendingOutput> pendingOutputs = new ArrayDeque<>(16);
    private final ArrayDeque<PendingOutput> outputPool = new ArrayDeque<>(16);
    private final BufferInfo drainInfo = new BufferInfo();
    private boolean drainScheduled;
    private DecoderPerformanceHints performanceHints;
    private boolean hintsActive;
    private boolean cpuTime;
    private final AtomicBoolean quiescePosted = new AtomicBoolean();

    private final Runnable drainOutputsRunnable = this::drainPendingOutputs;
    private final Runnable quiesceRunnable = this::runQuiesce;

    private void runQuiesce() {
        quiescePosted.set(false);
        r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
    }

    MediaCodecAsyncMode(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    static boolean shouldUseAsync(int videoFormat) {
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return false;
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return false;
        }
        // Real Android API 30+ defaults to async mode (override via debug.nightjar.async_codec).
        // Robolectric defaults to sync so existing sync-shadow tests continue exercising sync paths
        // unless they explicitly enable debug.nightjar.async_codec=1.
        boolean defaultOn = !"robolectric".equals(Build.FINGERPRINT);
        return MediaCodecHelper.debugSwitch(ASYNC_SWITCH, defaultOn);
    }

    boolean isActive() {
        return active;
    }

    void commitMode() {
        synchronized (lifecycleLock) {
            if (active) {
                modeCommitted = true;
            }
        }
    }

    void prepareForSetup(int videoFormat) {
        if (r.stopping || !shouldUseAsync(videoFormat)) {
            disableAndReset();
            return;
        }
        synchronized (lifecycleLock) {
            if (r.stopping) {
                return;
            }
            modeCommitted = false;
            quiescePosted.set(false);
            if (callbackThread == null || !callbackThread.isAlive()) {
                HandlerThread thread = new HandlerThread("Video - CodecAsync", Process.THREAD_PRIORITY_URGENT_DISPLAY);
                thread.start();
                callbackThread = thread;
                callbackHandler = new Handler(thread.getLooper());
            }
            if (availableInputBuffers == null) {
                availableInputBuffers = new ArrayBlockingQueue<>(INPUT_QUEUE_CAPACITY);
            } else {
                availableInputBuffers.clear();
            }
            active = true;
            LimeLog.info("MediaCodec async callback mode enabled");
        }
    }

    /**
     * Registers {@link MediaCodec.Callback} on {@code codec} before {@code configure()} and {@code start()}.
     * Falls back cleanly to synchronous mode during initial setup if the platform refuses async
     * registration; once {@link #commitMode()} has committed to async mode, rethrows so recovery
     * escalates cleanly to reset/rebuild instead of killing the async thread mid-stream.
     */
    void registerCallback(MediaCodec codec) {
        if (codec == null) {
            return;
        }
        final Handler handler;
        final int generation;
        final boolean committed;
        synchronized (lifecycleLock) {
            if (!active || r.stopping) {
                return;
            }
            committed = modeCommitted;
            handler = callbackHandler;
            if (handler == null) {
                if (committed) {
                    throw new IllegalStateException("MediaCodec async callback handler unavailable during recovery");
                }
                active = false;
                return;
            }
            generation = codecGeneration.incrementAndGet();
            pendingFlushCount.set(0);
            ArrayBlockingQueue<Integer> inputQueue = availableInputBuffers;
            if (inputQueue != null) {
                inputQueue.clear();
            }
        }
        try {
            codec.setCallback(new MediaCodec.Callback() {
                @Override
                public void onInputBufferAvailable(MediaCodec mc, int index) {
                    if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                            generation != codecGeneration.get() || mc != r.videoDecoder) {
                        return;
                    }
                    ArrayBlockingQueue<Integer> queue = availableInputBuffers;
                    if (queue != null && !queue.offer(index)) {
                        LimeLog.warning("Async input buffer queue overflow; flushing decoder");
                        if (r.codecRecoveryType.compareAndSet(
                                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH)) {
                            r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                        }
                    }
                }

                @Override
                public void onOutputBufferAvailable(MediaCodec mc, int index, BufferInfo info) {
                    if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                            generation != codecGeneration.get() || mc != r.videoDecoder) {
                        return;
                    }
                    // Stamp availability at callback entry (like Punktfunk) before coalescing.
                    long outputNs = r.nowNs();
                    enqueuePendingOutput(index, info.presentationTimeUs, outputNs, null);
                }

                @Override
                public void onError(MediaCodec mc, CodecException e) {
                    if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                            generation != codecGeneration.get() || mc != r.videoDecoder) {
                        return;
                    }
                    r.recovery.handleDecoderException(e);
                    r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
                }

                @Override
                public void onOutputFormatChanged(MediaCodec mc, MediaFormat format) {
                    if (!active || r.stopping || pendingFlushCount.get() > 0 ||
                            generation != codecGeneration.get() || mc != r.videoDecoder) {
                        return;
                    }
                    enqueuePendingOutput(-1, 0L, 0L, format);
                }
            }, handler);
        } catch (RuntimeException e) {
            if (committed) {
                LimeLog.warning("MediaCodec.setCallback failed during recovery (" + e + "); escalating");
                if (e instanceof IllegalStateException) {
                    throw e;
                }
                throw new IllegalStateException("MediaCodec.setCallback failed during recovery", e);
            }
            LimeLog.warning("MediaCodec.setCallback failed (" + e + "); falling back to sync mode");
            disableAndReset();
        }
    }

    private void enqueuePendingOutput(int index, long ptsUs, long outputNs, MediaFormat format) {
        synchronized (pendingOutputs) {
            Handler h = callbackHandler;
            if (h == null) {
                drainScheduled = false;
                return;
            }
            PendingOutput item = outputPool.pollFirst();
            if (item == null) {
                item = new PendingOutput();
            }
            item.index = index;
            item.ptsUs = ptsUs;
            item.outputNs = outputNs;
            item.format = format;
            pendingOutputs.addLast(item);
            if (!drainScheduled) {
                drainScheduled = true;
                if (!h.post(drainOutputsRunnable)) {
                    pendingOutputs.removeLast();
                    recycleOutputLocked(item);
                    drainScheduled = false;
                }
            }
        }
    }

    /** Starts ADPF performance hints on the async callback thread when the stream begins. */
    void startPerformanceHints() {
        Handler handler = callbackHandler;
        if (!active || handler == null) {
            return;
        }
        handler.post(() -> {
            if (!active || r.stopping) return;
            closePerformanceHintsLocked();
            performanceHints = new DecoderPerformanceHints(r.context, r.prefs.phonePerformanceHints, r.refreshRate);
            hintsActive = performanceHints.isActive();
            cpuTime = hintsActive && r.prefs.phonePerformanceHints &&
                    MediaCodecHelper.debugSwitch(DecoderPerformanceHints.CPU_TIME_SWITCH, true);
        });
    }

    /** Non-blocking poll for an already-available input buffer index; -1 if none ready. */
    int pollInputIndexImmediate() {
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (!active || queue == null) return -1;
        Integer idx = queue.poll();
        return idx != null && idx >= 0 ? idx : -1;
    }

    /** Waits up to {@code timeoutUs} for an available input buffer index; -1 if timed out or woken for stop. */
    int pollInputIndex(long timeoutUs) {
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (!active || queue == null) return -1;
        try {
            Integer idx = timeoutUs <= 0 ? queue.poll() : queue.poll(timeoutUs, TimeUnit.MICROSECONDS);
            return idx != null && idx >= 0 ? idx : -1;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return -1;
        }
    }

    /**
     * Polls the next already-decoded output coalesced on {@code callbackThread} without invoking
     * synchronous {@code dequeueOutputBuffer}. Called only on {@code callbackThread}.
     */
    int pollPendingOutput(BufferInfo outInfo) {
        synchronized (pendingOutputs) {
            PendingOutput next = pendingOutputs.peekFirst();
            if (next == null) {
                return MediaCodec.INFO_TRY_AGAIN_LATER;
            }
            if (next.format != null) {
                return MediaCodec.INFO_OUTPUT_FORMAT_CHANGED;
            }
            pendingOutputs.pollFirst();
            int index = next.index;
            outInfo.set(0, 0, next.ptsUs, 0);
            recycleOutputLocked(next);
            return index;
        }
    }

    /** Clears invalidated async buffers during codec recovery (called with threads quiesced). */
    void clearBuffersForRecovery() {
        if (!active) return;
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (queue != null) {
            queue.clear();
        }
        clearPendingOutputsLocked();
        Handler handler = callbackHandler;
        if (handler != null) {
            handler.removeCallbacks(drainOutputsRunnable);
        }
    }

    /**
     * Flushes {@code codec} and resumes async callbacks with a Looper barrier so stale callbacks
     * queued on {@code callbackHandler} prior to {@link MediaCodec#flush()} are discarded before
     * post-start callbacks are delivered.
     */
    void flushAndStart(MediaCodec codec) {
        if (codec == null) return;
        if (!active) {
            codec.flush();
            return;
        }
        Handler handler = callbackHandler;
        boolean fenced = false;
        if (handler != null) {
            pendingFlushCount.incrementAndGet();
            fenced = true;
        }
        try {
            ArrayBlockingQueue<Integer> queue = availableInputBuffers;
            if (queue != null) {
                queue.clear();
            }
            clearPendingOutputsLocked();
            codec.flush();
            if (fenced) {
                // Posted after synchronous flush() and before start(): executes after all pre-flush
                // messages already in callbackHandler's queue and before any post-start callbacks.
                if (!handler.post(() -> pendingFlushCount.updateAndGet(c -> Math.max(0, c - 1)))) {
                    pendingFlushCount.updateAndGet(c -> Math.max(0, c - 1));
                }
                fenced = false;
            }
            codec.start();
        } finally {
            if (fenced) {
                pendingFlushCount.updateAndGet(c -> Math.max(0, c - 1));
            }
        }
    }

    /**
     * Prompts the callback thread to enter {@link MediaCodecRecovery#doCodecRecoveryIfRequired}
     * promptly even when no new output frames are arriving from the codec.
     */
    void requestQuiesce() {
        if (!active) return;
        HandlerThread thread = callbackThread;
        Handler handler = callbackHandler;
        if (handler == null || thread == null || Thread.currentThread() == thread) {
            return;
        }
        if (quiescePosted.compareAndSet(false, true)) {
            if (!handler.post(quiesceRunnable)) {
                quiescePosted.set(false);
            }
        }
    }

    /**
     * Wakes any thread blocked in {@link #pollInputIndex} during shutdown or recovery.
     * Never clears the queue here: callers invoke this outside {@code codecRecoveryMonitor}, so
     * clearing could race with a freshly restarted codec and permanently discard live input buffer
     * indices. {@link #clearBuffersForRecovery()} clears under the recovery monitor once quiesced.
     */
    void wakeInputWaiters() {
        ArrayBlockingQueue<Integer> queue = availableInputBuffers;
        if (queue != null) {
            queue.offer(WAKE_SENTINEL);
        }
    }

    void prepareForStop() {
        if (!active) return;
        wakeInputWaiters();
        requestQuiesce();
    }

    void stopAndJoin() {
        HandlerThread thread;
        Handler handler;
        synchronized (lifecycleLock) {
            thread = callbackThread;
            handler = callbackHandler;
            active = false;
            modeCommitted = false;
            codecGeneration.incrementAndGet();
            pendingFlushCount.set(0);
            quiescePosted.set(false);
            callbackHandler = null;
            callbackThread = null;
            wakeInputWaiters();
            availableInputBuffers = null;
        }
        if (handler != null && thread != null) {
            if (!handler.post(() -> {
                clearPendingOutputsLocked();
                closePerformanceHintsLocked();
                thread.quit();
            })) {
                clearPendingOutputsLocked();
                thread.quit();
            }
            boolean interrupted = false;
            if (Thread.currentThread() != thread) {
                long deadlineMs = android.os.SystemClock.uptimeMillis() + STOP_JOIN_TIMEOUT_MS;
                while (thread.isAlive()) {
                    long remainingMs = deadlineMs - android.os.SystemClock.uptimeMillis();
                    if (remainingMs <= 0L) {
                        LimeLog.warning("Timed out waiting for async MediaCodec callback thread to stop");
                        thread.quit();
                        break;
                    }
                    try {
                        thread.join(remainingMs);
                    } catch (InterruptedException e) {
                        interrupted = true;
                    }
                }
            }
            if (interrupted) {
                Thread.currentThread().interrupt();
            }
        } else {
            clearPendingOutputsLocked();
        }
    }

    private void disableAndReset() {
        stopAndJoin();
    }

    private void clearPendingOutputsLocked() {
        synchronized (pendingOutputs) {
            while (!pendingOutputs.isEmpty()) {
                recycleOutputLocked(pendingOutputs.pollFirst());
            }
            drainScheduled = false;
        }
    }

    private void recycleOutputLocked(PendingOutput item) {
        item.format = null;
        if (outputPool.size() < 32) {
            outputPool.addLast(item);
        }
    }

    private void closePerformanceHintsLocked() {
        if (performanceHints != null) {
            performanceHints.close();
            performanceHints = null;
        }
        hintsActive = false;
        cpuTime = false;
    }

    private void drainPendingOutputs() {
        while (active && !r.stopping &&
                r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            int outIndex;
            long workStartNs;
            MediaFormat formatChange;
            synchronized (pendingOutputs) {
                PendingOutput item = pendingOutputs.pollFirst();
                if (item == null) {
                    drainScheduled = false;
                    break;
                }
                outIndex = item.index;
                workStartNs = item.outputNs;
                formatChange = item.format;
                if (formatChange == null) {
                    drainInfo.set(0, 0, item.ptsUs, 0);
                }
                recycleOutputLocked(item);
            }

            long workCpuStartNs = 0;
            try {
                if (formatChange != null) {
                    r.framePresenter.onOutputFormatChanged(formatChange);
                } else {
                    if (cpuTime) workCpuStartNs = Debug.threadCpuTimeNanos();
                    long outputDrainStartNs = r.elapsedNs();
                    r.framePresenter.handleDecodedOutput(outIndex, workStartNs, drainInfo, outputDrainStartNs);
                }
            } catch (IllegalStateException e) {
                r.recovery.handleDecoderException(e);
            } finally {
                if (formatChange == null && workStartNs != 0 && hintsActive && performanceHints != null) {
                    long workNs = cpuTime ? Debug.threadCpuTimeNanos() - workCpuStartNs :
                            System.nanoTime() - workStartNs;
                    if (r.submitHints) {
                        performanceHints.setSubmitThreads(r.submitWork.threadId(), r.submitWork.secondThreadId());
                        workNs += r.submitWork.take();
                    }
                    performanceHints.reportWorkDuration(workNs, r.refreshRate);
                }
                r.vulkanHelper.checkUpscaling();
                r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
            }
        }
        if (r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            r.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_RENDER_THREAD);
        }
    }
}
