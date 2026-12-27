package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceScreen;
import android.preference.TwoStatePreference;
import android.text.TextUtils;
import android.view.Display;

import com.limelight.R;
import com.limelight.binding.input.WheelSlots;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.GpuDriverStore;
import com.limelight.console.GameInfo;
import com.limelight.console.OpenPlay;
import com.limelight.ui.AppTheme;
import com.limelight.ui.PicturePosition;
import com.limelight.ui.VideoScaling;

import java.util.List;
import java.util.Map;

/**
 * Customized settings, the second entry of Settings' overview: every setting that is not at its default, from all sections, under
 * the section and group it is in. A row leads to the setting itself, as a search result does, and Back returns here. Desktop
 * Nightjar has it as the "Customized only" switch under its search field (Launcher::customized_switch).
 */
final class SettingsCustomized {
    static final String SECTION = "customized";
    /** The row that says nothing is changed. */
    static final String NOTHING_CHANGED = "customized_empty";

    private SettingsCustomized() { }

    static boolean showing(StreamSettings activity) {
        return SECTION.equals(activity.section) && activity.searchQuery.isEmpty();
    }

    /** Lists the changed settings that apply now, each group's under its heading. */
    static void fill(StreamSettingsFragment fragment, PreferenceScreen screen) {
        Context context = fragment.getActivity();
        SharedPreferences prefs = fragment.getPreferenceManager().getSharedPreferences();
        Map<String, ?> stored = prefs.getAll();
        for (Map.Entry<PreferenceCategory, List<Preference>> entry : fragment.searchCategories.entrySet()) {
            // Recommended's choices write the settings of other sections, which are listed there.
            if ("simple".equals(StreamSettings.sectionOf(entry.getKey().getKey()))) continue;
            PreferenceCategory group = null;
            for (Preference pref : entry.getValue()) {
                String key = pref.getKey();
                if (fragment.hidden.contains(key) || !changed(context, key, prefs, stored)) continue;
                if (group == null) {
                    group = new PreferenceCategory(context);
                    group.setTitle(StreamSettingsSearchAndSummaries.heading(fragment, entry.getKey()));
                    screen.addPreference(group);
                }
                Preference row = StreamSettingsSearchAndSummaries.link(fragment, pref);
                if (pref instanceof TwoStatePreference) row.setSummary(state(context, (TwoStatePreference) pref, stored.get(key)));
                group.addPreference(row);
            }
        }
        if (screen.getPreferenceCount() > 0) return;
        Preference none = new Preference(context);
        none.setKey(NOTHING_CHANGED);
        none.setTitle(R.string.settings_customized_empty);
        none.setSummary(R.string.settings_customized_empty_help);
        none.setSelectable(false);
        screen.addPreference(none);
    }

    /** A switch's value in words, since its row here has no switch, then what its own row says under its name. */
    private static CharSequence state(Context context, TwoStatePreference pref, Object stored) {
        boolean on = stored instanceof Boolean ? (Boolean) stored : pref.isChecked();
        String state = context.getString(on ? R.string.stream_enabled : R.string.stream_disabled);
        return TextUtils.isEmpty(pref.getSummary()) ? state : state + "\n" + pref.getSummary();
    }

    /**
     * Whether a setting is not at its default. Beyond {@link SettingRules#changed}, which compares with preferences.xml: the size and
     * frame rate start at this screen's own, and some rows keep their choice under other keys or outside the settings.
     */
    static boolean changed(Context context, String key, SharedPreferences prefs, Map<String, ?> stored) {
        switch (key) {
            case PreferenceConfiguration.RESOLUTION_PREF_STRING:
                if (!prefs.contains(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING)) break;
                return !prefs.getBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false);
            case PreferenceConfiguration.FPS_PREF_STRING:
                return prefs.contains(key) && PreferenceResolution.parseFps(PreferenceResolution.safeString(prefs, key, null))
                        != DisplayFrameRatePolicy.streamFrameRate(PreferenceResolution.panelMaxRefreshRate(context));
            case StreamSettings.AUTOMATIC_BITRATE_KEY:
                // Off shows the bitrate's own row, which says both.
                return false;
            case PreferenceConfiguration.BITRATE_PREF_STRING:
                return PreferenceResolution.isBitrateUserSet(prefs);
            case VideoScaling.PREF:
                return StreamSettingsSearchAndSummaries.storedVideoScaling(prefs) != VideoScaling.FIT;
            case PicturePosition.PREF:
                Display display = PreferenceConfiguration.activeDisplay(context);
                if (display == null) return false;
                int[] offset = PicturePosition.screenOffset(prefs, display);
                return offset[0] != 0 || offset[1] != 0;
            case TouchMode.PREF:
                return StreamSettingsSearchAndSummaries.storedTouchMode(prefs) != TouchMode.TRACKPAD;
            case StreamSettings.MOUSE_MODE_KEY:
                return MouseModeChoice.offered(context) && MouseModeChoice.read(context, prefs) != MouseModeChoice.AUTOMATIC;
            case StreamSettings.CONTROLLERS_KEY:
                return ControllersChoice.read(prefs) != ControllersChoice.PLAYER_EACH;
            case AppTheme.THEME:
                return ThemeChoice.read(prefs) != ThemeChoice.SYSTEM;
            case OpenPlay.SETTING:
                return !StartScreenChoice.HOME.equals(StartScreenChoice.read(prefs));
            case PreferenceConfiguration.LANGUAGE_PREF_STRING:
                // Android keeps an app's language itself from 13 on (LanguagePreference).
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    return !context.getSystemService(android.app.LocaleManager.class).getApplicationLocales().isEmpty();
                }
                break;
            case "radial_wheel_places":
                // Saved under the wheel's own key, and only while they are not the usual ones (WheelSlots).
                return !prefs.getString(WheelSlots.PREF, "").isEmpty();
            case "gpu_driver":
                return GpuDriverStore.selected(context) != null;
            case "game_info_steamgriddb":
                return !GameInfo.keyPrefs(context).getString(GameInfo.KEY_STEAMGRIDDB, "").trim().isEmpty();
            case "game_info_igdb_client_id":
                return !GameInfo.keyPrefs(context).getString(GameInfo.KEY_IGDB_ID, "").trim().isEmpty();
            default:
                break;
        }
        return SettingRules.changed(context, key, prefs, stored);
    }
}
