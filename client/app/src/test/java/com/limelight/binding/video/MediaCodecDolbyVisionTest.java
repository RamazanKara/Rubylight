package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import java.io.IOException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.*;

/**
 * The Dolby Vision decoders of a TCL C6K (MediaTek MT9689): profile 8 for HEVC streams and
 * profile 10 for AV1 streams, each taken only for its own codec.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class, MediaCodecDolbyVisionTest.FakeCodec.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MediaCodecDolbyVisionTest {
    private static final String PROFILE_8 = "c2.mtk.dvhe.st.decoder";
    private static final String PROFILE_10 = "c2.mtk.dvav1.10.decoder";

    @Implements(MediaCodec.class)
    public static class FakeCodec extends ShadowMediaCodec {
        static final List<String> calls = new ArrayList<>();
        static Runnable onDequeue;
        static int dequeueIndex = -1;
        static java.nio.ByteBuffer inputBuffer;

        @Implementation public int dequeueInputBuffer(long timeoutUs) {
            calls.add("dequeue");
            if (onDequeue != null) onDequeue.run();
            return dequeueIndex;
        }

        @Implementation public java.nio.ByteBuffer getInputBuffer(int index) {
            calls.add("getInputBuffer");
            return inputBuffer;
        }

        @Implementation public void queueInputBuffer(int index, int offset, int size, long ptsUs, int flags) {
            calls.add("queue");
        }

        @Implementation public void release() {
            calls.add("release");
        }
    }

    @Before
    public void setUp() {
        FakeCodec.calls.clear();
        FakeCodec.onDequeue = null;
        FakeCodec.dequeueIndex = -1;
        FakeCodec.inputBuffer = null;
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        MediaCodecHelper.forgetCodecList();
        ShadowMediaCodecList.addCodec(decoder("c2.mtk.avc.decoder", "video/avc", CodecProfileLevel.AVCProfileHigh));
        ShadowMediaCodecList.addCodec(decoder("c2.mtk.hevc.decoder", "video/hevc", CodecProfileLevel.HEVCProfileMain10));
        ShadowMediaCodecList.addCodec(decoder("c2.mtk.av1.decoder", "video/av01", CodecProfileLevel.AV1ProfileMain10));
        ShadowMediaCodecList.addCodec(decoder(PROFILE_8, HdrFormatPolicy.MIME_DOLBY_VISION,
                CodecProfileLevel.DolbyVisionProfileDvheSt));
        ShadowMediaCodecList.addCodec(decoder(PROFILE_10, HdrFormatPolicy.MIME_DOLBY_VISION,
                CodecProfileLevel.DolbyVisionProfileDvav110));
    }

    @After
    public void tearDown() {
        MediaCodecHelper.forgetCodecList();
    }

    private static MediaCodecInfo decoder(String name, String mime, int profile) {
        CodecProfileLevel level = new CodecProfileLevel();
        level.profile = profile;
        level.level = 0;
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true)
                .setIsSoftwareOnly(false).setCapabilities(
                        CodecCapabilitiesBuilder.newBuilder()
                                .setMediaFormat(MediaFormat.createVideoFormat(mime, 3840, 2160))
                                .setProfileLevels(new CodecProfileLevel[] {level})
                                .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build())
                .build();
    }

    private static MediaCodecDecoderRenderer renderer(Activity activity) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        return new MediaCodecDecoderRenderer(activity, prefs, null, 0, false, true, "", null);
    }

    private static String name(MediaCodecInfo decoder) {
        return decoder == null ? null : decoder.getName();
    }

    /** The Dolby Vision decoder the next decoder of {@code videoFormat} is, for an ANNOUNCE of {@code hdrFormat}. */
    private static String decoderFor(MediaCodecDecoderRenderer renderer, int videoFormat, int hdrFormat) {
        ReflectionHelpers.setField(renderer, "videoFormat", videoFormat);
        renderer.setAnnouncedHdrFormat(hdrFormat);
        return name(ReflectionHelpers.callInstanceMethod(renderer, "dolbyVisionDecoderForStream"));
    }

    @Test
    public void eachProfileIsLookedForByItsOwnProfile() {
        assertEquals(PROFILE_8, name(MediaCodecHelper.findDolbyVisionDecoder(CodecProfileLevel.DolbyVisionProfileDvheSt)));
        assertEquals(PROFILE_10, name(MediaCodecHelper.findDolbyVisionDecoder(CodecProfileLevel.DolbyVisionProfileDvav110)));
        assertNull(MediaCodecHelper.findDolbyVisionDecoder(CodecProfileLevel.DolbyVisionProfileDvheStn));
        assertEquals("8", MediaCodecHelper.dolbyVisionProfileName(CodecProfileLevel.DolbyVisionProfileDvheSt));
        assertEquals("10", MediaCodecHelper.dolbyVisionProfileName(CodecProfileLevel.DolbyVisionProfileDvav110));
    }

    @Test
    public void anHdrRendererFindsBothAndEachDecodesOnlyItsCodec() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(activity.get());
            assertEquals(PROFILE_8, name(ReflectionHelpers.getField(renderer, "dolbyVisionDecoder")));
            assertEquals(PROFILE_10, name(ReflectionHelpers.getField(renderer, "dolbyVisionAv1Decoder")));

            int hevc = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
            int av1 = MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
            assertEquals(PROFILE_10, decoderFor(renderer, av1, HdrFormatPolicy.DV_101));
            assertEquals(PROFILE_8, decoderFor(renderer, hevc, HdrFormatPolicy.DV_81));
            assertEquals(PROFILE_8, decoderFor(renderer, hevc, HdrFormatPolicy.DV_84));
            // A profile whose codec the handshake did not take, 8-bit, or no Dolby Vision asked for.
            assertNull(decoderFor(renderer, av1, HdrFormatPolicy.DV_81));
            assertNull(decoderFor(renderer, hevc, HdrFormatPolicy.DV_101));
            assertNull(decoderFor(renderer, MoonBridge.VIDEO_FORMAT_AV1_MAIN8, HdrFormatPolicy.DV_101));
            assertNull(decoderFor(renderer, av1, HdrFormatPolicy.PQ));
            assertNull(decoderFor(renderer, av1, 0));

            // After a failure the same stream goes to the AV1 decoder, until the next ANNOUNCE.
            decoderFor(renderer, av1, HdrFormatPolicy.DV_101);
            ReflectionHelpers.setField(renderer, "dolbyVisionFailed", true);
            assertNull(name(ReflectionHelpers.callInstanceMethod(renderer, "dolbyVisionDecoderForStream")));
            assertEquals(PROFILE_10, decoderFor(renderer, av1, HdrFormatPolicy.DV_101));
        }
    }

    @Test
    public void anSdrReportOrA444StreamTakesTheBaseDecoder() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(activity.get());
            int hevc = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
            int av1 = MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
            assertNull(decoderFor(renderer, MoonBridge.VIDEO_FORMAT_H265_REXT10_444, HdrFormatPolicy.DV_81));
            assertNull(decoderFor(renderer, MoonBridge.VIDEO_FORMAT_H265_REXT10_444, HdrFormatPolicy.DV_84));
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.FALSE);
            assertNull(decoderFor(renderer, hevc, HdrFormatPolicy.DV_81));
            assertNull(decoderFor(renderer, av1, HdrFormatPolicy.DV_101));
            ReflectionHelpers.setField(renderer, "currentHdrMode", Boolean.TRUE);
            assertEquals(PROFILE_8, decoderFor(renderer, hevc, HdrFormatPolicy.DV_81));
            assertEquals(PROFILE_10, decoderFor(renderer, av1, HdrFormatPolicy.DV_101));
        }
    }

    /** A slice alone, as a host that stopped sending RPUs sends it (nightjar#193). */
    private static final byte[] NO_RPU = {0, 0, 0, 1, 1 << 1, 0x01, 0x55, 0x55, (byte) 0x80};
    private static final byte[] WITH_RPU = {0, 0, 0, 1, 1 << 1, 0x01, 0x55, 0x55, (byte) 0x80,
            0, 0, 0, 1, (byte) (62 << 1), 0x01, 0x19, 0x08, (byte) 0x80};

    private static void submit(MediaCodecDecoderRenderer renderer, byte[] frame) {
        renderer.submitDecodeUnit(frame, frame.length, MoonBridge.BUFFER_TYPE_PICDATA, 1,
                MoonBridge.FRAME_TYPE_PFRAME, (char) 0, 1, 1, 1000, 0);
    }

    private static MediaCodecDecoderRenderer streaming(Activity activity, MediaCodec codec) {
        MediaCodecDecoderRenderer renderer = renderer(activity);
        decoderFor(renderer, MoonBridge.VIDEO_FORMAT_H265_MAIN10, HdrFormatPolicy.DV_81);
        ReflectionHelpers.setField(renderer, "videoDecoder", codec);
        ReflectionHelpers.setField(renderer, "dolbyVisionActive", true);
        // The render thread waits already: the input thread recovers.
        ReflectionHelpers.setField(renderer, "codecRecoveryThreadQuiescedFlags",
                (int) ReflectionHelpers.getStaticField(MediaCodecDecoderRenderer.class, "CR_FLAG_RENDER_THREAD"));
        return renderer;
    }

    @Test
    public void aFrameWithoutItsRpuNeverReachesTheDolbyVisionDecoder() throws IOException {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            MediaCodecDecoderRenderer renderer = streaming(activity.get(), codec);

            submit(renderer, NO_RPU);

            // The Dolby Vision decoder is gone for this stream: the next one set up is the HEVC decoder.
            assertEquals(true, ReflectionHelpers.getField(renderer, "dolbyVisionFailed"));
            assertEquals(false, ReflectionHelpers.getField(renderer, "dolbyVisionActive"));
            assertNull(name(ReflectionHelpers.callInstanceMethod(renderer, "dolbyVisionDecoderForStream")));
            assertTrue(FakeCodec.calls.toString(), FakeCodec.calls.contains("release"));
            assertFalse(FakeCodec.calls.toString(), FakeCodec.calls.contains("queue"));
        }
    }

    @Test
    public void aFrameWithItsRpuKeepsTheDolbyVisionDecoder() throws IOException {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            MediaCodecDecoderRenderer renderer = streaming(activity.get(), codec);

            // The frame gets as far as asking the decoder for an input buffer, where the stream stops.
            FakeCodec.onDequeue = () -> ReflectionHelpers.setField(renderer, "stopping", true);
            submit(renderer, WITH_RPU);

            assertEquals(Arrays.asList("dequeue"), FakeCodec.calls);
            assertEquals(false, ReflectionHelpers.getField(renderer, "dolbyVisionFailed"));
            assertEquals(true, ReflectionHelpers.getField(renderer, "dolbyVisionActive"));
            codec.release();
        }
    }

    @Test
    public void aDolbyVisionStreamIsLimitedRangeWhateverTheSetting() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            prefs.fullRange = true;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false,
                    true, "", null);
            assertEquals(MoonBridge.COLOR_RANGE_FULL, renderer.getPreferredColorRange());
            for (int format : new int[] {HdrFormatPolicy.DV_81, HdrFormatPolicy.DV_84, HdrFormatPolicy.DV_101}) {
                renderer.setAnnouncedHdrFormat(format);
                assertEquals(MoonBridge.COLOR_RANGE_LIMITED, renderer.getPreferredColorRange());
            }
            renderer.setAnnouncedHdrFormat(HdrFormatPolicy.PQ);
            assertEquals(MoonBridge.COLOR_RANGE_FULL, renderer.getPreferredColorRange());
        }
    }

    @Test
    public void fullRangeDolbyVisionOpensFullRangeOnlyWhenTheAnnounceAskedForIt() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            prefs.fullRange = true;
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false,
                    true, "", null);
            int hevc = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
            int asked = HdrFormatPolicy.DV_81 | HdrFormatPolicy.DV_81_FULL_RANGE;
            assertEquals(asked, renderer.hdrFormatRequest(HdrFormatPolicy.DV_81));
            assertEquals(HdrFormatPolicy.PQ, renderer.hdrFormatRequest(HdrFormatPolicy.PQ));

            assertEquals(PROFILE_8, decoderFor(renderer, hevc, asked));
            assertEquals(HdrFormatPolicy.DV_81, renderer.getAnnouncedHdrFormat());
            assertEquals(MoonBridge.COLOR_RANGE_FULL, renderer.getPreferredColorRange());
            // The ANNOUNCE did not ask for full range: the same decoder, limited range (nightjar#193).
            assertEquals(PROFILE_8, decoderFor(renderer, hevc, HdrFormatPolicy.DV_81));
            assertEquals(MoonBridge.COLOR_RANGE_LIMITED, renderer.getPreferredColorRange());

            prefs.fullRange = false;
            assertEquals(HdrFormatPolicy.DV_81, renderer.hdrFormatRequest(HdrFormatPolicy.DV_81));
        }
    }

    @Test
    public void theDolbyVisionFormatNamesTheProfileOfTheStreamsCodec() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(activity.get());
            for (int[] row : new int[][] {
                    {MoonBridge.VIDEO_FORMAT_AV1_MAIN10, CodecProfileLevel.DolbyVisionProfileDvav110},
                    {MoonBridge.VIDEO_FORMAT_H265_MAIN10, CodecProfileLevel.DolbyVisionProfileDvheSt}}) {
                ReflectionHelpers.setField(renderer, "videoFormat", row[0]);
                MediaFormat format = ReflectionHelpers.callInstanceMethod(renderer, "createBaseMediaFormat",
                        ReflectionHelpers.ClassParameter.from(String.class, HdrFormatPolicy.MIME_DOLBY_VISION));
                assertEquals(HdrFormatPolicy.MIME_DOLBY_VISION, format.getString(MediaFormat.KEY_MIME));
                assertEquals(row[1], format.getInteger(MediaFormat.KEY_PROFILE));
            }
            // The AV1 decoder itself gets no profile, as before.
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_AV1_MAIN10);
            MediaFormat av1 = ReflectionHelpers.callInstanceMethod(renderer, "createBaseMediaFormat",
                    ReflectionHelpers.ClassParameter.from(String.class, "video/av01"));
            assertFalse(av1.containsKey(MediaFormat.KEY_PROFILE));
        }
    }

    @Test
    public void av1DolbyVisionRuntimeFailureQuiescesBeforeWritingStalePrefetchedBufferAndFallsBackToAv1() throws IOException {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            MediaCodecDecoderRenderer renderer = renderer(activity.get());
            decoderFor(renderer, MoonBridge.VIDEO_FORMAT_AV1_MAIN10, HdrFormatPolicy.DV_101);
            ReflectionHelpers.setField(renderer, "videoDecoder", codec);
            ReflectionHelpers.setField(renderer, "dolbyVisionActive", true);
            ReflectionHelpers.setField(renderer, "recoveryAfterFailure", true);
            ReflectionHelpers.setField(renderer, "numFramesOut", 0);
            ReflectionHelpers.setField(renderer, "codecRecoveryThreadQuiescedFlags",
                    (int) ReflectionHelpers.getStaticField(MediaCodecDecoderRenderer.class, "CR_FLAG_RENDER_THREAD"));
            java.util.concurrent.atomic.AtomicInteger recoveryType =
                    ReflectionHelpers.getField(renderer, "codecRecoveryType");
            recoveryType.set(ReflectionHelpers.getStaticField(MediaCodecDecoderRenderer.class, "CR_RECOVERY_TYPE_RESET"));

            // Simulate a stale prefetched ByteBuffer left over from Frame 1 when the codec crashes
            // on the render thread before Frame 2 arrives (nightjar#249): writing to it throws.
            MediaCodecDecodeLoop decodeLoop = ReflectionHelpers.getField(renderer, "decodeLoop");
            decodeLoop.nextInputBuffer = java.nio.ByteBuffer.allocate(64).asReadOnlyBuffer();
            ReflectionHelpers.setField(decodeLoop, "nextInputBufferIndex", 0);

            java.nio.ByteBuffer av1Frame = java.nio.ByteBuffer.allocateDirect(8);
            av1Frame.put(new byte[] {0x12, 0x00, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00}).flip();
            int result = renderer.submitDirectDecodeUnit(av1Frame, 8, MoonBridge.BUFFER_TYPE_PICDATA, 2,
                    MoonBridge.FRAME_TYPE_PFRAME, (char) 0, 2, 2, 2000, 0);

            assertEquals(MoonBridge.DR_NEED_IDR, result);
            assertEquals(true, ReflectionHelpers.getField(renderer, "dolbyVisionFailed"));
            assertEquals(false, ReflectionHelpers.getField(renderer, "dolbyVisionActive"));
            assertNull(name(ReflectionHelpers.callInstanceMethod(renderer, "dolbyVisionDecoderForStream")));
            assertNull(decodeLoop.nextInputBuffer);
            assertTrue(FakeCodec.calls.toString(), FakeCodec.calls.contains("release"));
            assertFalse(FakeCodec.calls.toString(), FakeCodec.calls.contains("queue"));
        }
    }

    @Test
    public void prefetchDequeuesIndexWithoutCachingByteBufferAcrossFrames() throws IOException {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            MediaCodecDecoderRenderer renderer = renderer(activity.get());
            decoderFor(renderer, MoonBridge.VIDEO_FORMAT_AV1_MAIN10, HdrFormatPolicy.DV_101);
            ReflectionHelpers.setField(renderer, "videoDecoder", codec);
            FakeCodec.dequeueIndex = 0;
            FakeCodec.inputBuffer = java.nio.ByteBuffer.allocate(64);

            java.nio.ByteBuffer av1Frame = java.nio.ByteBuffer.allocateDirect(8);
            av1Frame.put(new byte[] {0x12, 0x00, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00}).flip();
            int result = renderer.submitDirectDecodeUnit(av1Frame, 8, MoonBridge.BUFFER_TYPE_PICDATA, 1,
                    MoonBridge.FRAME_TYPE_IDR, (char) 0, 1, 1, 1000, 0);

            assertEquals(MoonBridge.DR_OK, result);
            MediaCodecDecodeLoop decodeLoop = ReflectionHelpers.getField(renderer, "decodeLoop");
            assertNull("prefetch must not cache a raw DirectByteBuffer across frames", decodeLoop.nextInputBuffer);
            assertEquals(0, (int) ReflectionHelpers.getField(decodeLoop, "nextInputBufferIndex"));
            assertEquals(Arrays.asList("dequeue", "getInputBuffer", "queue", "dequeue"), FakeCodec.calls);
            codec.release();
        }
    }

    @Test
    public void hungDolbyVisionDecoderAfterVendorKeyRetryFallsBackToBaseLayerInsteadOfGivingUp() throws IOException {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            MediaCodecDecoderRenderer renderer = streaming(activity.get(), codec);
            // Simulate a DV decoder that already hung with vendor keys, rebuilt without them, and hung again at 0 frames.
            String decoderKey = VendorKeyHangs.key(PROFILE_8, HdrFormatPolicy.MIME_DOLBY_VISION);
            renderer.session.lowLatencyKeysDecoder = decoderKey;
            renderer.hungKeys.put(decoderKey, new MediaCodecDecoderRenderer.HungKeys(
                    java.util.Collections.singletonList("vendor.mtk.vdec.low-latency.mode=1"), false));
            renderer.lowLatencyKeysVendor = java.util.Collections.emptyList();
            renderer.framesOutAtHangReset = 0;
            renderer.numFramesOut = 0;
            renderer.hangResetTimeoutMs = 5000;

            assertTrue("DV decoder should trigger one base-layer fallback reset instead of giving up",
                    renderer.recovery.resetHungDecoder(2000));
            assertTrue(renderer.dolbyVisionFailed);
            assertEquals(-1, renderer.framesOutAtHangReset);
            assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET, renderer.codecRecoveryType.get());

            // Performing the queued recovery rebuilds onto the HEVC base layer decoder.
            assertTrue(renderer.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD));
            assertFalse("base-layer recovery leaves Dolby Vision inactive", renderer.dolbyVisionActive);
            assertNull(name(ReflectionHelpers.callInstanceMethod(renderer, "dolbyVisionDecoderForStream")));

            // Once on the base layer without remaining vendor-key retries, a subsequent hang gives up normally.
            renderer.lowLatencyKeysVendor = java.util.Collections.emptyList();
            renderer.framesOutAtHangReset = 0;
            assertFalse(renderer.recovery.resetHungDecoder(2000));
            renderer.stopping = true;
            codec.release();
        }
    }

    @Test
    public void av1DolbyVisionBaseFormatIncludesAv1CInCsd0AndDvvCInCsd2() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(activity.get());
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_AV1_MAIN10);
            ReflectionHelpers.setField(renderer, "initialWidth", 2560);
            ReflectionHelpers.setField(renderer, "initialHeight", 1600);
            ReflectionHelpers.setField(renderer, "refreshRate", 165);

            MediaFormat format = ReflectionHelpers.callInstanceMethod(renderer, "createBaseMediaFormat",
                    ReflectionHelpers.ClassParameter.from(String.class, HdrFormatPolicy.MIME_DOLBY_VISION));
            assertEquals(CodecProfileLevel.DolbyVisionProfileDvav110, format.getInteger(MediaFormat.KEY_PROFILE));
            assertTrue("AV1 Dolby Vision must set csd-0 (av1C)", format.containsKey("csd-0"));
            assertTrue("AV1 Dolby Vision must set csd-2 (dvvC)", format.containsKey("csd-2"));

            java.nio.ByteBuffer csd0 = format.getByteBuffer("csd-0");
            byte[] av1c = new byte[csd0.remaining()];
            csd0.get(av1c);
            assertArrayEquals(new byte[] {(byte) 0x81, 14, 0x4C, 0x00}, av1c);

            java.nio.ByteBuffer csd2 = format.getByteBuffer("csd-2");
            byte[] dvvc = new byte[csd2.remaining()];
            csd2.get(dvvc);
            assertEquals(24, dvvc.length);
            assertEquals(1, dvvc[0]); // dv_version_major
            assertEquals(0, dvvc[1]); // dv_version_minor
            assertEquals(10, (dvvc[2] >> 1) & 0x7F); // profile 10
            assertEquals(0x05, dvvc[3] & 0x07); // rpu_present=1, el_present=0, bl_present=1
            assertEquals(0x10, dvvc[4]); // bl_signal_compatibility_id=1

            // Verify level table across common AV1 modes.
            assertArrayEquals(new byte[] {(byte) 0x81, 9, 0x4C, 0x00},
                    MediaCodecSession.buildAv1ConfigRecord(1920, 1080, 60));
            assertArrayEquals(new byte[] {(byte) 0x81, 12, 0x4C, 0x00},
                    MediaCodecSession.buildAv1ConfigRecord(2560, 1600, 60));
            assertArrayEquals(new byte[] {(byte) 0x81, 13, 0x4C, 0x00},
                    MediaCodecSession.buildAv1ConfigRecord(3840, 2160, 60));

            // HEVC Dolby Vision continues to deliver VPS/SPS/PPS in-band without synthetic csd-0/csd-2.
            ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            MediaFormat hevcDv = ReflectionHelpers.callInstanceMethod(renderer, "createBaseMediaFormat",
                    ReflectionHelpers.ClassParameter.from(String.class, HdrFormatPolicy.MIME_DOLBY_VISION));
            assertFalse(hevcDv.containsKey("csd-0"));
            assertFalse(hevcDv.containsKey("csd-2"));
        }
    }
}
