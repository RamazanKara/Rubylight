package com.limelight.preferences;

import android.app.Application;
import android.content.Intent;
import android.content.SharedPreferences;
import android.preference.Preference;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.binding.input.WheelSlots;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

/** Customized settings lists what is not at its default, from every section, and each row leads to its setting and back. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "en", application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class SettingsCustomizedTest {
    private static final String PHONE = "en-w393dp-h852dp-port-xhdpi", TABLET = "en-w1280dp-h800dp-land-xhdpi",
            TV = "en-w960dp-h540dp-land-television-xhdpi";
    private static final String HOST_AUDIO = "checkbox_host_audio";
    private Application app;
    private SharedPreferences prefs;

    @Before @After
    public void clear() {
        app = RuntimeEnvironment.getApplication();
        prefs = PreferenceManager.getDefaultSharedPreferences(app);
        prefs.edit().clear().commit();
    }

    @Test @Config(qualifiers = PHONE)
    public void onAPhone() { listsAndLeads(); }

    @Test @Config(qualifiers = TABLET)
    public void onATablet() { listsAndLeads(); }

    @Test @Config(qualifiers = TV)
    public void onATv() { listsAndLeads(); }

    private void listsAndLeads() {
        Intent intent = new Intent(app, StreamSettings.class).putExtra(StreamSettings.EXTRA_SECTION, SettingsCustomized.SECTION);
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            StreamSettings screen = controller.get();
            SettingsStructureTest.settle(screen);
            assertEquals("nothing is changed", Collections.singletonList(SettingsCustomized.NOTHING_CHANGED), keys(screen));

            // Rows of three sections; two of them keep their choice in switches of other names.
            SharedPreferences.Editor editor = prefs.edit().putBoolean(HOST_AUDIO, true);
            ControllersChoice.save(editor, ControllersChoice.ONE_PLAYER);
            StartScreenChoice.save(prefs, editor, StartScreenChoice.PCS);
            editor.commit();
            SettingsStructureTest.settle(screen);
            assertEquals("each once, in the settings' order", Arrays.asList("search_result_controllers", "search_result_" + HOST_AUDIO,
                    "search_result_list_open_on_start"), keys(screen));
            Preference audio = page(screen).findPreference("search_result_" + HOST_AUDIO);
            assertTrue("a switch says its value", audio.getSummary().toString().startsWith(app.getString(R.string.stream_enabled)));

            audio.getOnPreferenceClickListener().onPreferenceClick(audio);
            SettingsStructureTest.settle(screen);
            assertEquals("the row leads to the setting", "audio", screen.section);
            assertNotNull(page(screen).findPreference(HOST_AUDIO));
            prefs.edit().putBoolean(HOST_AUDIO, false).commit();
            screen.getOnBackPressedDispatcher().onBackPressed();
            SettingsStructureTest.settle(screen);
            assertEquals("Back returns to the list", SettingsCustomized.SECTION, screen.section);
            assertEquals("without the setting set back meanwhile", Arrays.asList("search_result_controllers",
                    "search_result_list_open_on_start"), keys(screen));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A new install stores this screen's size and frame rate: neither is the player's change. */
    @Test
    public void whatFollowsTheScreenIsNotCustomized() {
        String rate = Integer.toString(com.limelight.binding.video.DisplayFrameRatePolicy.streamFrameRate(
                PreferenceResolution.panelMaxRefreshRate(app)));
        prefs.edit().putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, "2560x1440")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, true)
                .putString(PreferenceConfiguration.FPS_PREF_STRING, rate)
                .putInt(PreferenceConfiguration.BITRATE_PREF_STRING, 12345)
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, false).commit();
        assertFalse(changed(PreferenceConfiguration.RESOLUTION_PREF_STRING));
        assertFalse(changed(PreferenceConfiguration.FPS_PREF_STRING));
        assertFalse(changed(PreferenceConfiguration.BITRATE_PREF_STRING));

        // 1280x720 is preferences.xml's default, and still a choice here.
        prefs.edit().putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, "1280x720")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false)
                .putString(PreferenceConfiguration.FPS_PREF_STRING, "24")
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, true).commit();
        assertTrue(changed(PreferenceConfiguration.RESOLUTION_PREF_STRING));
        assertTrue(changed(PreferenceConfiguration.FPS_PREF_STRING));
        assertTrue(changed(PreferenceConfiguration.BITRATE_PREF_STRING));
        assertFalse("the bitrate's row says it", changed(StreamSettings.AUTOMATIC_BITRATE_KEY));
    }

    /** The wheel's row keeps the player's places under another key, which is there only once they are changed. */
    @Test
    public void theWheelsPlacesAreCustomizedOnceSaved() {
        assertFalse(changed("radial_wheel_places"));
        prefs.edit().putString(WheelSlots.PREF, "saved places").commit();
        assertTrue(changed("radial_wheel_places"));
    }

    private boolean changed(String key) {
        return SettingsCustomized.changed(app, key, prefs, prefs.getAll());
    }

    private static PreferenceScreen page(StreamSettings screen) {
        return ((StreamSettings.SettingsFragment) SettingsStructureTest.shown(screen)).getPreferenceScreen();
    }

    /** The page's rows by key, whatever group they are in. */
    private static List<String> keys(StreamSettings screen) {
        List<String> keys = new ArrayList<>();
        PreferenceScreen page = page(screen);
        for (int i = 0; i < page.getPreferenceCount(); i++) {
            Preference entry = page.getPreference(i);
            if (entry instanceof PreferenceGroup) keys.addAll(SettingsStructureTest.keys((PreferenceGroup) entry));
            else keys.add(entry.getKey());
        }
        return keys;
    }
}
