package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.os.Looper;
import android.preference.Preference;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.binding.input.ControllerButtonMap;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/** Button remapping for one PC or game: its row in their settings, and the editor over the main mapping. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerRemapsEditorTest {
    private static final int A = KeyEvent.KEYCODE_BUTTON_A, B = KeyEvent.KEYCODE_BUTTON_B, X = KeyEvent.KEYCODE_BUTTON_X;
    private static final int PADDLE = ControllerButtonMap.sourceForKey(0, 0x2c4);
    private static final String PAD = "usb:28de:1302";

    private final Application app = RuntimeEnvironment.getApplication();
    private final ControllerMapLayers.Scope pc = ControllerMapLayers.Scope.pc("pc-1");
    private final ControllerMapLayers.Scope game = ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 7);

    @After
    public void clear() {
        for (String name : new String[] {ControllerMapLayers.PREFERENCES, "ControllerButtonMaps", "ControllerAxisMaps",
                "AppStreamSettings", "HostStreamProfiles", StreamProfiles.PREFERENCES}) {
            app.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    private void remap(ControllerMapLayers.Scope scope, String control, Integer value) {
        ControllerMapLayers.Layer layer = ControllerMapLayers.layer(app, scope, PAD);
        layer.set(control, value);
        ControllerMapLayers.save(app, scope, PAD, "Steam Controller", layer);
    }

    private ActivityController<ControllerMappingActivity> editor(ControllerMapLayers.Scope scope) {
        Intent intent = new Intent(app, ControllerMappingActivity.class).putExtra(ControllerMappingActivity.EXTRA_KEY, PAD)
                .putExtra(ControllerMappingActivity.EXTRA_NAME, "Steam Controller").putExtra("controller.scope.name", "Racer");
        if (scope != null) scope.putInto(intent);
        return Robolectric.buildActivity(ControllerMappingActivity.class, intent).setup();
    }

    private static void idle() {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
    }

    private static AlertDialog dialog() {
        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        assertTrue(dialog.isShowing());
        return dialog;
    }

    private static List<String> items(AlertDialog dialog) {
        List<String> items = new ArrayList<>();
        for (int i = 0; i < dialog.getListView().getAdapter().getCount(); i++) {
            items.add(dialog.getListView().getAdapter().getItem(i).toString());
        }
        return items;
    }

    private static void pick(String item) {
        AlertDialog dialog = dialog();
        int index = items(dialog).indexOf(item);
        assertTrue(item + " in " + items(dialog), index >= 0);
        dialog.getListView().performItemClick(null, index, index);
        idle();
    }

    /** Opens the choices of a button through the list of buttons, with no controller connected. */
    private void openButton(ControllerMappingActivity activity, String button) {
        ReflectionHelpers.<View>getField(activity, "listButton").performClick();
        idle();
        pick(button);
    }

    /** A Steam Controller the stream reads over Bluetooth is offered also where Android shows no input device for it. */
    @Test
    public void aSteamControllerConnectedOverBluetoothAloneIsOffered() throws Exception {
        android.bluetooth.BluetoothManager manager = app.getSystemService(android.bluetooth.BluetoothManager.class);
        android.bluetooth.BluetoothDevice pad = manager.getAdapter().getRemoteDevice("00:11:22:33:44:55");
        Shadows.shadowOf(pad).setName("Steam Controller");
        Shadows.shadowOf(manager.getAdapter()).setEnabled(true);
        Shadows.shadowOf(manager.getAdapter()).setBondedDevices(java.util.Collections.singleton(pad));
        String key = "usb:28de:1303";
        Intent intent = new Intent(app, ControllerMappingActivity.class);
        pc.putInto(intent);
        ControllerMappingActivity activity = Robolectric.buildActivity(ControllerMappingActivity.class, intent).setup().get();
        java.util.concurrent.Callable<java.util.Map<String, String>> connected =
                () -> ReflectionHelpers.callInstanceMethod(ControllerMappingActivity.class, activity, "connectedControllers");
        Shadows.shadowOf(app).grantPermissions(android.Manifest.permission.BLUETOOTH_CONNECT);
        assertFalse("paired but not connected", connected.call().containsKey(key));
        Shadows.shadowOf(manager).addDevice(android.bluetooth.BluetoothProfile.GATT,
                android.bluetooth.BluetoothProfile.STATE_CONNECTED, pad);
        assertEquals("Steam Controller", connected.call().get(key));
        Shadows.shadowOf(app).denyPermissions(android.Manifest.permission.BLUETOOTH_CONNECT);
        assertFalse("without the permission", connected.call().containsKey(key));
    }

    /** The texts of the mapping list's rows: each its name, where it is set, and what it sends. */
    private static String rows(ControllerMappingActivity activity) {
        StringBuilder texts = new StringBuilder();
        texts(ReflectionHelpers.getField(activity, "mappingList"), texts);
        return texts.toString();
    }

    private static void texts(View view, StringBuilder into) {
        if (view.getVisibility() != View.VISIBLE) return;
        if (view instanceof TextView && ((TextView) view).length() > 0) into.append(((TextView) view).getText()).append('|');
        if (!(view instanceof ViewGroup)) return;
        for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) texts(((ViewGroup) view).getChildAt(i), into);
    }

    private String paddle(int number) {
        return app.getString(R.string.controller_button_paddle, number);
    }

    private String from(int layer, String does) {
        return app.getString(R.string.controller_remaps_inherit, app.getString(layer), does);
    }

    @Test
    public void aBackPaddleIsRemappedForOneGameAndGetsItsDefaultBack() {
        ControllerButtonMap main = new ControllerButtonMap();
        main.put(PADDLE, B);
        main.save(app, PAD);
        try (ActivityController<ControllerMappingActivity> screen = editor(game)) {
            ControllerMappingActivity activity = screen.get();
            assertTrue(rows(activity), rows(activity).contains(paddle(1) + "|" + app.getString(R.string.settings_from_main) + "|B|"));
            assertEquals(View.GONE, ReflectionHelpers.<View>getField(activity, "resetButton").getVisibility());

            openButton(activity, paddle(1));
            List<String> choices = items(dialog());
            assertEquals(from(R.string.settings_from_main, "B"), choices.get(0));
            assertEquals(app.getString(R.string.controller_remaps_default), choices.get(1));
            assertEquals(app.getString(R.string.controller_mapping_disabled), choices.get(2));
            assertEquals(0, dialog().getListView().getCheckedItemPosition());
            pick("X");
            assertEquals(X, ControllerMapLayers.forStream(app, game, PAD).buttons.map(PADDLE));
            assertTrue(rows(activity), rows(activity).contains(paddle(1) + "|" + app.getString(R.string.settings_custom) + "|X|"));

            openButton(activity, paddle(1));
            assertEquals("X", items(dialog()).get(dialog().getListView().getCheckedItemPosition()));
            pick(app.getString(R.string.controller_remaps_default));
            assertEquals(ControllerButtonMap.UNMAPPED, ControllerMapLayers.forStream(app, game, PAD).buttons.map(PADDLE));

            openButton(activity, paddle(1));
            assertEquals(1, dialog().getListView().getCheckedItemPosition());
            pick(from(R.string.settings_from_main, "B"));
            assertFalse(ControllerMapLayers.remaps(app, game));
            assertEquals(B, ControllerButtonMap.load(app, PAD).map(PADDLE));
        }
    }

    @Test
    public void theGamesPageSaysWhatItsPcSetAndResetsOnlyItsOwn() {
        ControllerButtonMap main = new ControllerButtonMap();
        main.put(A, B);
        main.save(app, PAD);
        remap(pc, ControllerMapLayers.button(PADDLE), A);
        remap(pc, ControllerMapLayers.axis(ControllerAxisMap.LT), 0);
        remap(game, ControllerMapLayers.button(A), X);
        try (ActivityController<ControllerMappingActivity> screen = editor(game)) {
            ControllerMappingActivity activity = screen.get();
            String shown = rows(activity), fromPc = app.getString(R.string.controller_remaps_from_pc);
            assertTrue(shown, shown.contains("A|" + app.getString(R.string.settings_custom) + "|X|"));
            assertTrue(shown, shown.contains(paddle(1) + "|" + fromPc + "|A|"));
            String trigger = app.getResources().getStringArray(R.array.controller_axes)[ControllerAxisMap.LT];
            assertTrue(shown, shown.contains(trigger + "|" + fromPc + "|" + app.getString(R.string.controller_mapping_disabled) + "|"));
            assertFalse("Connect as is the main settings'", shown.contains(app.getString(R.string.controller_connect_as)));

            openButton(activity, paddle(1));
            assertEquals(from(R.string.controller_remaps_from_pc, "A"), items(dialog()).get(0));
            dialog().dismiss();

            View reset = ReflectionHelpers.getField(activity, "resetButton");
            assertEquals(View.VISIBLE, reset.getVisibility());
            reset.performClick();
            assertFalse(ControllerMapLayers.remaps(app, game));
            assertTrue(ControllerMapLayers.remaps(app, pc));
            assertEquals(B, ControllerButtonMap.load(app, PAD).map(A));
        }
    }

    /** Sticks invert, triggers do not, and a direction may send a button. */
    @Test
    public void axesAndDirectionsAreChosenHereToo() {
        String[] axes = app.getResources().getStringArray(R.array.controller_axes);
        try (ActivityController<ControllerMappingActivity> screen = editor(game)) {
            ControllerMappingActivity activity = screen.get();
            String[][] choices = {
                    {axes[ControllerAxisMap.LY], app.getString(R.string.controller_axes_inverted, axes[ControllerAxisMap.LY])},
                    {axes[ControllerAxisMap.LT], axes[ControllerAxisMap.RT]},
                    {axes[6], app.getResources().getStringArray(R.array.controller_dpad_targets)[0]}};
            for (String[] choice : choices) {
                ReflectionHelpers.<View>getField(activity, "axisButton").performClick();
                idle();
                pick(choice[0]);
                pick(choice[1]);
            }
            ControllerAxisMap played = ControllerMapLayers.forStream(app, game, PAD).axes;
            assertEquals(ControllerAxisMap.LY, played.source(ControllerAxisMap.LY));
            assertTrue(played.inverted(ControllerAxisMap.LY));
            assertEquals(ControllerAxisMap.RT, played.source(ControllerAxisMap.LT));
            assertEquals(ControllerAxisMap.DPAD_TARGETS[0], played.dpadTarget(0));
            assertTrue("the main mapping stays", ControllerAxisMap.load(app, PAD).isEmpty());
        }
    }

    @Test
    public void theMainMappingOffersThePaddlesToo() {
        try (ActivityController<ControllerMappingActivity> screen = editor(null)) {
            openButton(screen.get(), paddle(4));
            pick("A");
            assertEquals(A, ControllerButtonMap.load(app, PAD).map(ControllerButtonMap.sourceForKey(0, 0x2c7)));
        }
    }

    /** A controller that is not connected stays in reach while the game has remaps for it. */
    @Test
    public void aControllerWithRemapsCanBeChosenWhileItIsAway() {
        remap(game, ControllerMapLayers.button(A), X);
        Intent intent = new Intent(app, ControllerMappingActivity.class);
        game.putInto(intent);
        try (ActivityController<ControllerMappingActivity> screen =
                     Robolectric.buildActivity(ControllerMappingActivity.class, intent).setup()) {
            View choose = ReflectionHelpers.getField(screen.get(), "deviceButton");
            assertEquals(View.VISIBLE, choose.getVisibility());
            choose.performClick();
            idle();
            pick("Steam Controller");
            assertTrue(rows(screen.get()), rows(screen.get()).startsWith("A|" + app.getString(R.string.settings_custom) + "|X|"));
        }
    }

    private static HostStreamSettings.SettingsFragment page(HostStreamSettings screen) {
        return (HostStreamSettings.SettingsFragment) screen.getFragmentManager().findFragmentById(R.id.host_profile_settings);
    }

    @Test
    public void aGamesSettingsOpenItsRemapsAndResetThemOnSave() {
        remap(pc, ControllerMapLayers.button(A), B);
        remap(game, ControllerMapLayers.button(A), X);
        Intent intent = HostStreamSettings.intentForGame(app, "pc-1", "Den PC", "game-uuid", 7, "Racer");
        try (ActivityController<HostStreamSettings> controller =
                     Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
            HostStreamSettings screen = controller.get();
            Preference row = page(screen).findPreference("controller_buttons");
            assertNotNull(row);
            assertEquals(app.getString(R.string.controller_mapping_title), row.getTitle().toString());
            row.getOnPreferenceClickListener().onPreferenceClick(row);
            Intent opened = Shadows.shadowOf(screen).getNextStartedActivity();
            assertEquals(ControllerMappingActivity.class.getName(), opened.getComponent().getClassName());
            assertEquals(X, ControllerMapLayers.forStream(app, ControllerMapLayers.Scope.from(opened), PAD).buttons.map(A));

            assertFalse(screen.findViewById(R.id.host_profile_save).isEnabled());
            Preference reset = page(screen).findPreference("reset");
            assertNotNull(reset);
            assertTrue(reset.isEnabled());
            reset.getOnPreferenceClickListener().onPreferenceClick(reset);
            idle();
            dialog().getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            idle();
            assertTrue("kept until Save", ControllerMapLayers.remaps(app, game));
            screen.findViewById(R.id.host_profile_save).performClick();
            assertFalse(ControllerMapLayers.remaps(app, game));
            assertTrue("the PC's stay", ControllerMapLayers.remaps(app, pc));
        }
    }

    /** The remaps of a game with a new cover may be under its old number alone, where its page does not see them. */
    @Test
    public void aGamesResetCountsForRemapsUnderItsOldNumber() {
        remap(ControllerMapLayers.Scope.game("pc-1", "", null, 4), ControllerMapLayers.button(A), X);
        AppStreamSettings.save(app, "pc-1", "game-uuid", 7, HostStreamProfile.deserialize("v2;hdr=true"));
        Intent intent = HostStreamSettings.intentForGame(app, "pc-1", "Den PC", "game-uuid", 7, "Racer");
        try (ActivityController<HostStreamSettings> controller =
                     Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
            HostStreamSettings screen = controller.get();
            Preference reset = page(screen).findPreference("reset");
            assertTrue(reset.isEnabled());
            reset.getOnPreferenceClickListener().onPreferenceClick(reset);
            idle();
            dialog().getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            idle();
            screen.findViewById(R.id.host_profile_save).performClick();
        }
        AppStreamSettings.adoptIdOnly(app, "pc-1", "game-uuid", 4);
        assertFalse(ControllerMapLayers.remaps(app, game));
    }

    /** The editor saves at once, so a reset still waiting for Save takes effect as it opens. Discard takes that back. */
    @Test
    public void discardBringsBackTheRemapsAResetTookFromTheEditor() {
        for (boolean save : new boolean[] {false, true}) {
            remap(game, ControllerMapLayers.button(A), X);
            Intent intent = HostStreamSettings.intentForGame(app, "pc-1", "Den PC", "game-uuid", 7, "Racer");
            try (ActivityController<HostStreamSettings> controller =
                         Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
                HostStreamSettings screen = controller.get();
                Preference reset = page(screen).findPreference("reset");
                reset.getOnPreferenceClickListener().onPreferenceClick(reset);
                idle();
                dialog().getButton(AlertDialog.BUTTON_POSITIVE).performClick();
                idle();
                Preference row = page(screen).findPreference("controller_buttons");
                row.getOnPreferenceClickListener().onPreferenceClick(row);
                assertFalse("the editor starts from the reset", ControllerMapLayers.remaps(app, game));
                remap(game, ControllerMapLayers.button(B), A);

                // Android may have let the page go behind the editor.
                controller.pause().stop();
                android.os.Bundle state = new android.os.Bundle();
                controller.saveInstanceState(state);
                try (ActivityController<HostStreamSettings> back =
                             Robolectric.buildActivity(HostStreamSettings.class, intent).setup(state)) {
                    assertTrue(back.get().findViewById(R.id.host_profile_save).isEnabled());
                    back.get().getOnBackPressedDispatcher().onBackPressed();
                    idle();
                    dialog().getButton(save ? AlertDialog.BUTTON_POSITIVE : AlertDialog.BUTTON_NEGATIVE).performClick();
                    idle();
                    assertTrue(back.get().isFinishing());
                }
                ControllerButtonMap played = ControllerMapLayers.forStream(app, game, PAD).buttons;
                assertEquals(save ? ControllerButtonMap.UNMAPPED : X, played.map(A));
                assertEquals(save ? A : ControllerButtonMap.UNMAPPED, played.map(B));
            }
            clear();
        }
    }

    /** Android shows a Bluetooth Steam Controller as a mouse and keyboard, not as a controller. */
    @Test
    public void aBluetoothSteamControllerIsChosenThoughAndroidSeesNoGamepad() {
        android.view.InputDevice device = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Steam Ctrl");
        ReflectionHelpers.setField(device, "mId", 7);
        ReflectionHelpers.setField(device, "mVendorId", 0x28de);
        ReflectionHelpers.setField(device, "mProductId", 0x1303);
        ReflectionHelpers.setField(device, "mSources", android.view.InputDevice.SOURCE_MOUSE | android.view.InputDevice.SOURCE_KEYBOARD);
        Shadows.shadowOf((android.hardware.input.InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(device);
        Intent intent = new Intent(app, ControllerMappingActivity.class);
        game.putInto(intent);
        try (ActivityController<ControllerMappingActivity> screen =
                     Robolectric.buildActivity(ControllerMappingActivity.class, intent).setup()) {
            openButton(screen.get(), paddle(1));
            pick("X");
            // The key its Bluetooth driver plays with.
            assertEquals(X, ControllerMapLayers.forStream(app, game, "usb:28de:1303").buttons.map(PADDLE));
        }
    }

    /** As on the desktop, a game can remap a controller the main settings know while it is away. */
    @Test
    public void aControllerWithAMainMappingCanBeChosenForAGame() {
        try (ActivityController<ControllerMappingActivity> screen = editor(null)) {
            openButton(screen.get(), paddle(1));
            pick("A");
        }
        ControllerButtonMap older = new ControllerButtonMap();
        older.put(A, B);
        older.save(app, "usb:045e:0b13");
        Intent intent = new Intent(app, ControllerMappingActivity.class);
        game.putInto(intent);
        try (ActivityController<ControllerMappingActivity> screen =
                     Robolectric.buildActivity(ControllerMappingActivity.class, intent).setup()) {
            ReflectionHelpers.<View>getField(screen.get(), "deviceButton").performClick();
            idle();
            List<String> known = items(dialog());
            assertEquals(known.toString(), 2, known.size());
            assertTrue("saved before names were kept: " + known, known.stream().anyMatch(name -> name.contains("045e:0b13")));
            pick("Steam Controller");
            assertTrue(rows(screen.get()), rows(screen.get()).startsWith(paddle(1) + "|" + app.getString(R.string.settings_from_main) + "|A|"));
        }
    }

    @Test
    public void aProfileHasNoRemaps() {
        Intent intent = new Intent(app, HostStreamSettings.class).putExtra(HostStreamSettings.EXTRA_MODE, "PROFILE")
                .putExtra(HostStreamSettings.EXTRA_PROFILE_ID, StreamProfiles.create(app, "TV", new HostStreamProfile()));
        try (ActivityController<HostStreamSettings> controller =
                     Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
            assertNull(page(controller.get()).findPreference("controller_buttons"));
            assertNotNull(page(controller.get()).findPreference("emulated_controller"));
        }
    }
}
