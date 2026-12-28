package com.limelight.binding.input.driver;

import android.app.Application;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = DualSenseHapticsTest.FailingWaveformBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class DualSenseHapticsTest {
    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class FailingWaveformBridge {
        static volatile CountDownLatch writeFails;
        static volatile CountDownLatch writing;

        @Implementation protected static void __staticInitializer__() { }

        @Implementation public static boolean writeUsbHaptics(long handle, byte[] samples) {
            if (writing != null) writing.countDown();
            awaitUninterruptibly(writeFails);
            return false;
        }

        @Implementation public static boolean sendControllerAudio(int kind, byte[] payload) { return true; }
    }

    @Test
    public void appSwitchEmptiesAllThreeUsbAudioQueuesWithoutClosingTheRoute() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        FailingWaveformBridge.writing = new CountDownLatch(1);
        UsbDeviceConnection connection = ReflectionHelpers.callConstructor(UsbDeviceConnection.class,
                from(UsbDevice.class, null));
        DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                from(UsbManager.class, null), from(UsbDevice.class, null), from(UsbDeviceConnection.class, connection));
        DualSenseHaptics haptics = new DualSenseHaptics(audio, active -> {});
        try {
            assertTrue(FailingWaveformBridge.writing.await(2, TimeUnit.SECONDS));
            haptics.offer(0, new byte[] {1, 0, 1, 0});
            haptics.speaker(0, new byte[] {1, 0, 1, 0});
            haptics.headphones(new short[] {1, 1}, 2, 1);
            for (String name : new String[] {"queue", "speaker", "headphones"}) {
                DualSenseHapticsQueue queue = ReflectionHelpers.getField(haptics, name);
                assertEquals(name, 1, queue.queuedFrames());
            }
            haptics.discardPlayback();
            assertTrue(haptics.isReady());
            for (String name : new String[] {"queue", "speaker", "headphones"}) {
                DualSenseHapticsQueue queue = ReflectionHelpers.getField(haptics, name);
                assertEquals(name, 0, queue.queuedFrames());
            }
        } finally {
            FailingWaveformBridge.writeFails.countDown();
            haptics.close();
            FailingWaveformBridge.writing = null;
        }
    }

    @Test
    public void microphoneIsLeftAloneWhereTheKernelCannotReportTheUsbSpeed() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        UsbDeviceConnection connection = ReflectionHelpers.callConstructor(UsbDeviceConnection.class,
                from(UsbDevice.class, null));
        DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                from(UsbManager.class, null), from(UsbDevice.class, null), from(UsbDeviceConnection.class, connection));
        ReflectionHelpers.setField(audio, "speedUnknown", true);
        DualSenseHaptics haptics = new DualSenseHaptics(audio, active -> { });
        CountDownLatch rounds = new CountDownLatch(3);
        java.util.concurrent.atomic.AtomicBoolean started = new java.util.concurrent.atomic.AtomicBoolean();
        haptics.microphone(new DualSenseHaptics.Microphone() {
            @Override public boolean enabled() { return true; }
            @Override public boolean start() { started.set(true); return false; }
            @Override public void finish() { }
            @Override public void samples(byte[] pcm, int length) { }
            @Override public void ready(boolean ready) { rounds.countDown(); }
            @Override public void closed() { }
        });
        try {
            assertTrue(rounds.await(5, TimeUnit.SECONDS));
            assertFalse(haptics.hasMicrophone());
            assertFalse("capture was tried", started.get());
        } finally {
            FailingWaveformBridge.writeFails.countDown();
            haptics.close();
        }
    }

    @Test
    public void theMuteLightFollowsTheSharedMuteAlsoWithoutAControllerMicrophone() throws Exception {
        for (boolean speedUnknown : new boolean[] {false, true}) {
            FailingWaveformBridge.writeFails = new CountDownLatch(1);
            UsbDeviceConnection usb = ReflectionHelpers.callConstructor(UsbDeviceConnection.class,
                    from(UsbDevice.class, null));
            DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                    from(UsbManager.class, null), from(UsbDevice.class, null), from(UsbDeviceConnection.class, usb));
            ReflectionHelpers.setField(audio, "speedUnknown", speedUnknown);
            DualSenseHaptics haptics = new DualSenseHaptics(audio, active -> { });
            try {
                StreamingMicrophone connection = new StreamingMicrophone();
                DualSenseController controller = new DualSenseController(
                        Shadow.newInstanceOf(UsbDevice.class), null, 42, null, null);
                ReflectionHelpers.setField(controller, "haptics", haptics);
                ReflectionHelpers.setField(controller, "audioConnection", connection);
                for (boolean muted : new boolean[] {false, true, false}) {
                    connection.muted = muted;
                    ReflectionHelpers.setField(controller, "lastAudioFlags", -1);
                    ReflectionHelpers.callInstanceMethod(controller, "updateAudioState");
                    int flags = ReflectionHelpers.getField(controller, "lastAudioFlags");
                    assertEquals("offered to the host", !speedUnknown, (flags & 2) != 0);
                    assertEquals(muted, (flags & 8) != 0);
                    assertEquals("mute light", muted, ReflectionHelpers.getField(controller, "audioMuted"));
                }
            } finally {
                FailingWaveformBridge.writeFails.countDown();
                haptics.close();
            }
        }
    }

    /** A stream whose microphone may be used. */
    private static final class StreamingMicrophone extends NvConnection {
        boolean muted;

        StreamingMicrophone() {
            super(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override public boolean canSendControllerInput() { return true; }
        @Override public boolean controllerMicrophonePermitted() { return true; }
        @Override public boolean isMicrophoneMuted() { return muted; }
    }

    @Test
    public void outputThatEndsIsNoLongerReadyWhenItReportsThat() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        UsbDeviceConnection connection = ReflectionHelpers.callConstructor(UsbDeviceConnection.class,
                from(UsbDevice.class, null));
        DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                from(UsbManager.class, null), from(UsbDevice.class, null), from(UsbDeviceConnection.class, connection));
        java.util.concurrent.atomic.AtomicReference<DualSenseHaptics> output =
                new java.util.concurrent.atomic.AtomicReference<>();
        java.util.concurrent.atomic.AtomicBoolean readyWhenReported = new java.util.concurrent.atomic.AtomicBoolean(true);
        CountDownLatch reported = new CountDownLatch(1);
        output.set(new DualSenseHaptics(audio, active -> {
            readyWhenReported.set(output.get().isReady());
            reported.countDown();
        }));
        FailingWaveformBridge.writeFails.countDown();
        assertTrue(reported.await(5, TimeUnit.SECONDS));
        // The route list reads this state then. If it were still ready, the status would stay "Ready".
        assertFalse(readyWhenReported.get());
        output.get().close();
    }

    @Test
    public void closingDoesNotWaitForAWorkerStuckInUsbAudioCleanup() throws Exception {
        FailingWaveformBridge.writeFails = new CountDownLatch(1);
        CountDownLatch microphoneStuck = new CountDownLatch(1);
        CountDownLatch unstick = new CountDownLatch(1);
        UsbDeviceConnection connection = ReflectionHelpers.callConstructor(UsbDeviceConnection.class,
                from(UsbDevice.class, null));
        DualSenseUsbAudio audio = ReflectionHelpers.callConstructor(DualSenseUsbAudio.class,
                from(UsbManager.class, null), from(UsbDevice.class, null), from(UsbDeviceConnection.class, connection));
        DualSenseHaptics haptics = new DualSenseHaptics(audio, active -> { });
        haptics.microphone(new DualSenseHaptics.Microphone() {
            @Override public boolean enabled() { return false; }
            @Override public boolean start() { return false; }
            @Override public void finish() { }
            @Override public void samples(byte[] pcm, int length) { }
            @Override public void ready(boolean ready) {
                // A capture-side callback that does not return while the controller fails.
                microphoneStuck.countDown();
                awaitUninterruptibly(unstick);
            }
            @Override public void closed() { }
        });
        ExecutorService mainThread = Executors.newSingleThreadExecutor();
        try {
            assertTrue(microphoneStuck.await(2, TimeUnit.SECONDS));
            // The waveform output fails; its worker now waits for the stuck microphone worker.
            FailingWaveformBridge.writeFails.countDown();
            long started = System.nanoTime();
            mainThread.submit(haptics::close).get(2, TimeUnit.SECONDS);
            long waitedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - started);
            assertTrue("Stopping the controller waited " + waitedMs + " ms",
                    waitedMs < DualSenseHaptics.CLOSE_WAIT_MS + 1000);
            assertFalse(haptics.isReady());
        } finally {
            unstick.countDown();
            mainThread.shutdownNow();
        }
    }

    private static void awaitUninterruptibly(CountDownLatch latch) {
        boolean interrupted = false;
        while (true) {
            try {
                latch.await();
                break;
            } catch (InterruptedException e) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }
}
