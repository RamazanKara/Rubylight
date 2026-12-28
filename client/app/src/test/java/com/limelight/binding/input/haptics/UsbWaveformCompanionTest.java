/** USB waveform discovery, forwarding and non-blocking teardown. */
package com.limelight.binding.input.haptics;

import android.app.Application;
import android.content.Context;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.hardware.usb.UsbRequest;
import android.os.Parcelable;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.driver.DualSenseController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.nio.ByteBuffer;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(
        sdk = 34,
        application = Application.class,
        shadows = {
                com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
                UsbWaveformCompanionTest.BlockingUsbManagerShadow.class,
                UsbWaveformCompanionTest.BlockingUsbConnectionShadow.class,
                UsbWaveformCompanionTest.FakeUsbRequestShadow.class
        },
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UsbWaveformCompanionTest {
    private static volatile CountDownLatch controlEnteredLatch;
    private static volatile CountDownLatch releaseControlLatch;
    private static final AtomicReference<Thread> openThread = new AtomicReference<>();
    private static final AtomicInteger controlCallCount = new AtomicInteger();

    @Implements(UsbManager.class)
    public static class BlockingUsbManagerShadow extends ShadowUsbManager {
        @Override
        @Implementation
        protected UsbDeviceConnection openDevice(UsbDevice device) {
            return Shadow.newInstanceOf(UsbDeviceConnection.class);
        }
    }

    @Implements(UsbDeviceConnection.class)
    public static class BlockingUsbConnectionShadow {
        @Implementation
        protected boolean claimInterface(UsbInterface intf, boolean force) {
            return !force;
        }

        @Implementation
        protected boolean releaseInterface(UsbInterface intf) {
            return true;
        }

        @Implementation
        protected void close() {
        }

        @Implementation
        protected int controlTransfer(
                int requestType, int request, int value, int index,
                byte[] buffer, int length, int timeout) {
            controlCallCount.incrementAndGet();
            openThread.compareAndSet(null, Thread.currentThread());
            CountDownLatch entered = controlEnteredLatch;
            if (entered != null) {
                entered.countDown();
            }
            CountDownLatch gate = releaseControlLatch;
            if (gate != null) {
                try {
                    gate.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            return length;
        }
    }

    @Implements(UsbRequest.class)
    public static class FakeUsbRequestShadow {
        @Implementation
        protected boolean initialize(UsbDeviceConnection connection, UsbEndpoint endpoint) {
            return true;
        }

        @Implementation
        protected boolean queue(ByteBuffer buffer) {
            return true;
        }

        @Implementation
        protected boolean cancel() {
            return true;
        }

        @Implementation
        protected void close() {
        }
    }

    private Context context;
    private ShadowUsbManager shadowUsb;
    private ControllerHandler handler;
    private UsbWaveformCompanion companion;
    private DualSenseController dualSense;

    @Before
    public void setUp() {
        controlEnteredLatch = null;
        releaseControlLatch = null;
        openThread.set(null);
        controlCallCount.set(0);

        context = RuntimeEnvironment.getApplication();
        shadowUsb = Shadow.extract(context.getSystemService(Context.USB_SERVICE));
        NvConnection conn = new NvConnection(
                null,
                new ComputerDetails.AddressTuple("127.0.0.1", 47989),
                47984,
                "test",
                new StreamConfiguration.Builder().build(),
                null,
                null);
        handler = new ControllerHandler(
                Robolectric.buildActivity(android.app.Activity.class).create().get(),
                conn,
                null,
                new PreferenceConfiguration()) {
            @Override
            public short findUniqueInputSlotForUsb(int vendorId, int productId) {
                return (short) 0;
            }

            @Override
            public synchronized void collectActiveDualSenses(
                    Map<String, DualSenseController> controllers, Map<String, Short> slots) {
                if (dualSense != null) {
                    controllers.put(dualSense.getUsbDeviceName(), dualSense);
                    slots.put(dualSense.getUsbDeviceName(), (short) 0);
                }
            }
        };
    }

    @After
    public void tearDown() {
        if (releaseControlLatch != null) {
            releaseControlLatch.countDown();
        }
        if (companion != null) {
            companion.stop();
        }
        UsbWaveformCompanion.clearForwardingHolds();
    }

    private static UsbDevice fakeKishiUltra(String deviceName) {
        UsbEndpoint endpoint = ReflectionHelpers.callConstructor(
                UsbEndpoint.class,
                ReflectionHelpers.ClassParameter.from(int.class, UsbConstants.USB_DIR_OUT | 0x04),
                ReflectionHelpers.ClassParameter.from(int.class, UsbConstants.USB_ENDPOINT_XFER_INT),
                ReflectionHelpers.ClassParameter.from(
                        int.class, WaveformBackendRegistry.KishiUsbHapticProfile.HAPTICS_MAX_PACKET_SIZE),
                ReflectionHelpers.ClassParameter.from(int.class, 1));

        UsbInterface iface = ReflectionHelpers.callConstructor(
                UsbInterface.class,
                ReflectionHelpers.ClassParameter.from(
                        int.class, WaveformBackendRegistry.KishiUsbHapticProfile.HAPTICS_INTERFACE_ID),
                ReflectionHelpers.ClassParameter.from(int.class, 0),
                ReflectionHelpers.ClassParameter.from(String.class, "Kishi Sensa"),
                ReflectionHelpers.ClassParameter.from(int.class, UsbConstants.USB_CLASS_HID),
                ReflectionHelpers.ClassParameter.from(int.class, 0),
                ReflectionHelpers.ClassParameter.from(int.class, 0));
        ReflectionHelpers.callInstanceMethod(
                iface,
                "setEndpoints",
                ReflectionHelpers.ClassParameter.from(Parcelable[].class, new Parcelable[]{endpoint}));

        UsbDevice device = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(device, "mName", deviceName);
        ReflectionHelpers.setField(device, "mVendorId", WaveformBackendRegistry.VID_RAZER);
        ReflectionHelpers.setField(device, "mProductId", WaveformBackendRegistry.PID_KISHI_ULTRA);
        ReflectionHelpers.setField(device, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(device, "mInterfaces", new UsbInterface[]{iface});
        return device;
    }

    private static UsbDevice fakeDualSense(String deviceName) {
        UsbEndpoint endpoint = ReflectionHelpers.callConstructor(
                UsbEndpoint.class,
                ReflectionHelpers.ClassParameter.from(int.class, UsbConstants.USB_DIR_OUT | 0x01),
                ReflectionHelpers.ClassParameter.from(int.class, UsbConstants.USB_ENDPOINT_XFER_ISOC),
                ReflectionHelpers.ClassParameter.from(int.class, 392),
                ReflectionHelpers.ClassParameter.from(int.class, 1));
        UsbInterface iface = ReflectionHelpers.callConstructor(
                UsbInterface.class,
                ReflectionHelpers.ClassParameter.from(int.class, 1),
                ReflectionHelpers.ClassParameter.from(int.class, 1),
                ReflectionHelpers.ClassParameter.from(String.class, "Audio"),
                ReflectionHelpers.ClassParameter.from(int.class, UsbConstants.USB_CLASS_AUDIO),
                ReflectionHelpers.ClassParameter.from(int.class, 2),
                ReflectionHelpers.ClassParameter.from(int.class, 0));
        ReflectionHelpers.callInstanceMethod(
                iface,
                "setEndpoints",
                ReflectionHelpers.ClassParameter.from(Parcelable[].class, new Parcelable[]{endpoint}));

        UsbDevice device = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(device, "mName", deviceName);
        ReflectionHelpers.setField(device, "mVendorId", WaveformBackendRegistry.VID_SONY);
        ReflectionHelpers.setField(device, "mProductId", WaveformBackendRegistry.PID_DUALSENSE);
        ReflectionHelpers.setField(device, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(device, "mInterfaces", new UsbInterface[]{iface});
        return device;
    }

    /** A claimed DualSense in a given waveform state, without USB. */
    private static final class FakeDualSense extends DualSenseController {
        volatile boolean ready, failed, endsBeforeListener;
        volatile Runnable uiListener;

        FakeDualSense(UsbDevice device) {
            super(device, null, 1, null, null);
        }

        @Override
        public boolean isWaveformReady() {
            return ready;
        }

        @Override
        public boolean isWaveformFailed() {
            return failed;
        }

        @Override
        public void setWaveformUiListener(Runnable listener) {
            uiListener = listener;
            if (listener != null && endsBeforeListener) {
                ready = false;
                failed = true;
            }
        }
    }

    private WaveformBackendRegistry.RouteSnapshot awaitRoute(WaveformBackendRegistry.Availability availability)
            throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        while (System.nanoTime() < deadline) {
            for (WaveformBackendRegistry.RouteSnapshot route : companion.getRoutes()) {
                if (route.availability == availability) {
                    return route;
                }
            }
            Thread.sleep(10);
        }
        throw new AssertionError("No route became " + availability);
    }

    private static void awaitRouteReady(UsbWaveformCompanion companion, String deviceKey)
            throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        while (System.nanoTime() < deadline) {
            for (WaveformBackendRegistry.RouteSnapshot snap : companion.getRoutes()) {
                if (deviceKey.equals(snap.deviceKey)
                        && snap.availability == WaveformBackendRegistry.Availability.READY) {
                    return;
                }
            }
            Thread.sleep(10);
        }
        fail("Timed out waiting for companion route READY for " + deviceKey + ": " + companion.getRoutes());
    }

    private static void assertOpening(UsbHapticsCompanion<?> source, UsbDevice device) throws Exception {
        assertTrue("USB open did not begin on background executor", controlEnteredLatch.await(3, TimeUnit.SECONDS));
        assertFalse("a blocked open still owns the interface", source.awaitDeviceReleaseLocal(device, 0L));
    }

    @Test
    public void dualSenseWhoseOutputCannotOpenShowsFailedInsteadOfInitializing() throws Exception {
        UsbDevice device = fakeDualSense("/dev/bus/usb/001/060");
        shadowUsb.addOrUpdateUsbDevice(device, true);
        companion = new UsbWaveformCompanion(context, handler, dev -> false);

        companion.refresh();
        assertFalse(awaitRoute(WaveformBackendRegistry.Availability.INITIALIZING).canTest);

        FakeDualSense failed = new FakeDualSense(device);
        failed.failed = true;
        dualSense = failed;
        companion.refresh();
        WaveformBackendRegistry.RouteSnapshot route = awaitRoute(WaveformBackendRegistry.Availability.FAILED);
        assertEquals(0, route.playerSlot);
        assertFalse(route.canTest);
        assertFalse(route.canRequestPermission);

        // Plugged in again, and this time the output opens.
        FakeDualSense ready = new FakeDualSense(device);
        ready.ready = true;
        dualSense = ready;
        companion.refresh();
        assertTrue(awaitRoute(WaveformBackendRegistry.Availability.READY).canTest);

        // The output ends during the stream. The controller only tells its listener.
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        while (ready.uiListener == null && System.nanoTime() < deadline) Thread.sleep(10);
        ready.ready = false;
        ready.failed = true;
        ready.uiListener.run();
        assertFalse(awaitRoute(WaveformBackendRegistry.Availability.FAILED).canTest);

        // It ends after its state was read but before there is a listener to tell.
        FakeDualSense ending = new FakeDualSense(device);
        ending.ready = ending.endsBeforeListener = true;
        dualSense = ending;
        companion.refresh();
        deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        while (!ending.failed && System.nanoTime() < deadline) Thread.sleep(10);
        assertTrue(ending.failed);
        assertFalse(awaitRoute(WaveformBackendRegistry.Availability.FAILED).canTest);
    }

    @Test
    public void refreshOffloadsBlockingUsbOpenOffCallerThread() throws Exception {
        UsbDevice kishi = fakeKishiUltra("/dev/bus/usb/001/050");
        shadowUsb.addOrUpdateUsbDevice(kishi, true);

        controlEnteredLatch = new CountDownLatch(1);
        releaseControlLatch = new CountDownLatch(1);

        companion = new UsbWaveformCompanion(context, handler, dev -> false);

        long startNs = System.nanoTime();
        companion.refresh();
        long refreshMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
        assertTrue("refresh() blocked caller thread: " + refreshMs + "ms", refreshMs < 100L);
        assertOpening(companion, kishi);
        assertNotNull(openThread.get());
        assertNotEquals("controlTransfer ran on caller thread", Thread.currentThread(), openThread.get());
        assertEquals("UsbWaveformCompanion", openThread.get().getName());

        releaseControlLatch.countDown();
        awaitRouteReady(companion, kishi.getDeviceName());
    }

    @Test
    public void forwardingWaitsOnlyForOpensFromItsOwnCompanionType() throws Exception {
        UsbDevice kishi = fakeKishiUltra("/dev/bus/usb/001/054");
        shadowUsb.addOrUpdateUsbDevice(kishi, true);
        controlEnteredLatch = new CountDownLatch(1);
        releaseControlLatch = new CountDownLatch(1);
        companion = new UsbWaveformCompanion(context, handler, dev -> false);
        companion.start();
        assertOpening(companion, kishi);

        assertTrue(UsbRumbleCompanion.awaitDeviceRelease(kishi, 0L));
        assertFalse(UsbWaveformCompanion.awaitDeviceRelease(kishi, 0L));
        releaseControlLatch.countDown();
        assertTrue(UsbWaveformCompanion.awaitDeviceRelease(kishi, 3000L));
    }

    @Test
    public void stopToggleTestAndCancelAllTestsNeverBlockCallerOnUsbControlTransfer() throws Exception {
        UsbDevice kishi = fakeKishiUltra("/dev/bus/usb/001/051");
        shadowUsb.addOrUpdateUsbDevice(kishi, true);

        companion = new UsbWaveformCompanion(context, handler, dev -> false);
        companion.start();
        awaitRouteReady(companion, kishi.getDeviceName());

        // Block any subsequent USB control transfers (test enable, test disable, motor off).
        CountDownLatch entered = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        controlEnteredLatch = entered;
        releaseControlLatch = release;

        long t0 = System.nanoTime();
        companion.toggleTestPulse(kishi.getDeviceName());
        assertTrue(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - t0) < 100L);
        assertTrue(entered.await(3, TimeUnit.SECONDS));

        long t1 = System.nanoTime();
        companion.cancelAllTests();
        companion.stop();
        long stopMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - t1);
        assertTrue("cancelAllTests()/stop() blocked caller thread: " + stopMs + "ms", stopMs < 150L);

        release.countDown();
    }

    @Test
    public void releaseDeviceForForwardingOffloadsTeardownAndMarksRouteBusyImmediately() throws Exception {
        UsbDevice kishi = fakeKishiUltra("/dev/bus/usb/001/052");
        shadowUsb.addOrUpdateUsbDevice(kishi, true);

        companion = new UsbWaveformCompanion(context, handler, dev -> false);
        companion.start();
        awaitRouteReady(companion, kishi.getDeviceName());

        CountDownLatch release = new CountDownLatch(1);
        releaseControlLatch = release;

        long startNs = System.nanoTime();
        UsbWaveformCompanion.releaseActiveDevice(kishi);
        long releaseMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
        assertTrue("releaseActiveDevice() blocked caller thread: " + releaseMs + "ms", releaseMs < 100L);

        WaveformBackendRegistry.RouteSnapshot found = null;
        for (WaveformBackendRegistry.RouteSnapshot snap : companion.getRoutes()) {
            if (kishi.getDeviceName().equals(snap.deviceKey)) {
                found = snap;
            }
        }
        assertNotNull(found);
        assertEquals(WaveformBackendRegistry.Availability.BUSY, found.availability);

        release.countDown();
        assertTrue(UsbWaveformCompanion.awaitDeviceRelease(kishi, 3000L));
    }

    @Test
    public void kishiStopAsyncDoesNotJoinBlockedTestThread() throws Exception {
        UsbDevice kishi = fakeKishiUltra("/dev/bus/usb/001/053");
        shadowUsb.addOrUpdateUsbDevice(kishi, true);
        UsbManager usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        KishiUsbHapticsSink sink = KishiUsbHapticsSink.open(usbManager, kishi);
        assertNotNull(sink);

        try {
            CountDownLatch entered = new CountDownLatch(1);
            CountDownLatch release = new CountDownLatch(1);
            controlEnteredLatch = entered;
            releaseControlLatch = release;

            sink.testChannels();
            assertTrue(entered.await(3, TimeUnit.SECONDS));

            long startNs = System.nanoTime();
            sink.stopAsync();
            long stopAsyncMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
            assertTrue("stopAsync() blocked caller: " + stopAsyncMs + "ms", stopAsyncMs < 50L);
            assertFalse(sink.isOperational());
            assertFalse(sink.isTesting());

            release.countDown();
            assertTrue(sink.awaitShutdown(3000L));
        } finally {
            if (releaseControlLatch != null) {
                releaseControlLatch.countDown();
            }
            sink.stopAsync();
        }
    }
}
