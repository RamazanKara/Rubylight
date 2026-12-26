package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.Context;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.HostStreamProfile;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class StreamProfileSummaryTest {
    private Context context;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        context.getSharedPreferences("AppStreamSettings", Context.MODE_PRIVATE).edit().clear().commit();
    }

    @Test
    public void theValuesLineNamesResolutionFrameRateAndBitrate() {
        assertEquals("1920\u00a0×\u00a01080, 60\u00a0FPS, 40\u00a0Mbps", StreamProfileSummary.values(context, 1920, 1080, 60, 40000));
        assertEquals("1280\u00a0×\u00a0720, 120\u00a0FPS, 12.5\u00a0Mbps", StreamProfileSummary.values(context, 1280, 720, 120, 12500));
    }

    @Test
    public void summaryUsesStableIdWhenNativeSourceHasNoAppUuid() {
        HostStreamProfile game = new HostStreamProfile();
        game.bitrate = 55000;
        AppStreamSettings.save(context, "pc1", "uuid-portal", 11, game);
        ComputerDetails host = new ComputerDetails();
        host.uuid = "pc1";
        host.caps = HostCapabilities.UNKNOWN;

        StreamProfileSummary summary = StreamProfileSummary.of(context, host, null, "uuid-portal", 99);
        assertTrue(summary.values, summary.values.contains("55"));
        assertNotNull(summary.layers);
        assertEquals("a bitrate is no controller setting", context.getString(R.string.game_uses_defaults), summary.controller);
    }

    @Test
    public void theControllerLineNamesTheHighestLayerWithControllerSettingsOrRemaps() {
        ComputerDetails host = new ComputerDetails();
        host.uuid = "pc1";
        host.caps = HostCapabilities.UNKNOWN;
        android.content.SharedPreferences remaps = context.getSharedPreferences("ControllerMapLayers", Context.MODE_PRIVATE);
        String remap = "{\"pad\":{\"b96\":0,\"name\":\"Pad\"}}";
        try {
            assertEquals(context.getString(R.string.game_uses_defaults), controller(host));
            remaps.edit().putString("pc1", remap).commit();
            assertEquals(context.getString(R.string.game_uses_pc), controller(host));
            remaps.edit().putString("pc1/uuid:portal", remap).commit();
            assertEquals(context.getString(R.string.game_uses_overrides), controller(host));
            remaps.edit().clear().commit();
            HostStreamProfile own = new HostStreamProfile();
            own.emulatedController = "xbox";
            AppStreamSettings.save(context, "pc1", "portal", 11, own);
            assertEquals(context.getString(R.string.game_uses_overrides), controller(host));
        } finally {
            remaps.edit().clear().commit();
        }
    }

    private String controller(ComputerDetails host) {
        return StreamProfileSummary.of(context, host, "portal", null, 11).controller;
    }
}
