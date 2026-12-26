package com.limelight.preferences;

import com.limelight.ui.NightjarActivity;
import androidx.core.view.ViewCompat;
import com.google.android.material.button.MaterialButton;
import com.limelight.ui.NavigationDialogBuilder;
import android.os.Bundle;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.driver.SteamControllerBleManager;
import com.limelight.ui.TopAppBar;
import com.limelight.ui.ControllerStudioCardView;
import com.limelight.utils.UiHelper;

import java.util.Map;

/**
 * Lets the user choose what each physical controller button sends to the host: in the main mapping, or for one PC or game only
 * ({@link ControllerMapLayers}), where every control nothing is chosen for follows the layers under it.
 */
public class ControllerMappingActivity extends NightjarActivity {
    private TextView deviceView;
    private RowPage rows;
    private LinearLayout mappingList;
    private Button resetButton;
    private String deviceKey;
    private String deviceName;
    // What the controller plays with: the main mapping, or in a scope that and the remaps over it.
    private ControllerButtonMap map;
    private ControllerAxisMap axisMap;
    /** The PC or game the page is for; null in the main settings. */
    private ControllerMapLayers.Scope scope;
    /** The scope's own remaps of this controller, and what it does without them. */
    private ControllerMapLayers.Layer own;
    private ControllerMapLayers.Maps merged, under;
    private MaterialButton axisButton, listButton, deviceButton;
    private ControllerStudioCardView studio;
    static final String EXTRA_KEY = "controller.key";
    static final String EXTRA_NAME = "controller.name";
    private static final String EXTRA_SCOPE_NAME = "controller.scope.name";
    private boolean capturing;
    private int previewId = Integer.MIN_VALUE;
    private final androidx.activity.OnBackPressedCallback captureBack =
            new androidx.activity.OnBackPressedCallback(false) {
                @Override
                public void handleOnBackPressed() {
                    setCapturing(false);
                    refresh();
                }
            };

    /** The remaps of one PC or game, whose name the title says. */
    static void show(android.app.Activity activity, ControllerMapLayers.Scope scope, String name) {
        android.content.Intent intent = new android.content.Intent(activity, ControllerMappingActivity.class)
                .putExtra(EXTRA_SCOPE_NAME, name);
        scope.putInto(intent);
        activity.startActivity(intent);
    }

    private void setCapturing(boolean active) {
        capturing = active;
        captureBack.setEnabled(active);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getOnBackPressedDispatcher().addCallback(this, captureBack);
        UiHelper.setLocale(this);
        scope = ControllerMapLayers.Scope.from(getIntent());
        String title = getString(R.string.controller_mapping_title);
        android.widget.FrameLayout page = SubPage.alone(this, scope == null ? title :
                getString(R.string.controller_remaps_title, title, getIntent().getStringExtra(EXTRA_SCOPE_NAME)), this::finish);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        rows = new RowPage(root);
        rows.text(getText(scope == null ? R.string.controller_mapping_intro : R.string.controller_remaps_summary));

        deviceView = rows.heading("");
        ViewCompat.setAccessibilityLiveRegion(deviceView, ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE);

        studio = new ControllerStudioCardView(this);
        studio.setMapScope(scope);
        // The card keeps 8 dp free around it, for its place in a list; here it stands on the page's margin.
        LinearLayout.LayoutParams card = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        card.setMarginStart(getResources().getDimensionPixelOffset(R.dimen.settings_list_outset));
        card.setMarginEnd(getResources().getDimensionPixelOffset(R.dimen.settings_list_outset));
        root.addView(studio, card);

        com.limelight.ui.WrapRow buttons = rows.buttons();
        rows.button(buttons, R.string.controller_mapping_capture, true, () -> {
            setCapturing(true);
            deviceView.setText(R.string.controller_mapping_press);
        }).setId(R.id.controller_mapping_capture);
        listButton = rows.button(buttons, R.string.controller_mapping_buttons, false, this::chooseButton);
        axisButton = rows.button(buttons, R.string.controller_axes_title, false, this::chooseAxis);
        deviceButton = rows.button(buttons, R.string.controller_mapping_choose_device, false, this::chooseDevice);

        mappingList = rows.group(null);

        if (scope == null) {
            com.limelight.ui.RowGroup more = rows.group(null);
            rows.action(more, getText(R.string.controller_test_open), null, rows.open(more),
                    () -> startActivity(new android.content.Intent(this, ControllerTestActivity.class)
                            .addFlags(android.content.Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)));
            rows.action(more, getText(R.string.stick_calibration_title), null, rows.open(more),
                    () -> startActivity(new android.content.Intent(this, StickCalibrationActivity.class)));
        } else {
            rows.text(getText(R.string.controller_remaps_main_only));
        }

        com.limelight.ui.GlassButton reset = rows.button(rows.buttons(), R.string.controller_mapping_reset, false, () -> {
            if (scope == null) {
                map = new ControllerButtonMap(deviceKey);
                axisMap = new ControllerAxisMap();
                saveMain();
            } else {
                own.clear();
                ControllerMapLayers.save(this, scope, deviceKey, deviceName, own);
                reloadMaps();
            }
            refresh();
        });
        reset.setDanger();
        resetButton = reset;

        TopAppBar.addScrollingBody(page, root);
        UiHelper.notifyNewRootView(this);

        if (!selectFromTester(getIntent())) selectSingleConnectedController();
    }

    @Override protected void onNewIntent(android.content.Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        setCapturing(false);
        if (selectFromTester(intent)) refresh();
    }

    private boolean selectFromTester(android.content.Intent intent) {
        String key = intent.getStringExtra(EXTRA_KEY);
        if (key == null) return false;
        previewId = Integer.MIN_VALUE;
        deviceKey = key;
        deviceName = intent.getStringExtra(EXTRA_NAME);
        reloadMaps();
        return true;
    }

    @Override protected void onResume() {
        super.onResume();
        if (deviceKey != null) reloadMaps();
        studio.syncFromPreferences(android.preference.PreferenceManager.getDefaultSharedPreferences(this));
        refresh();
    }

    @Override protected void onPause() {
        setCapturing(false);
        previewId = Integer.MIN_VALUE;
        studio.clearInput();
        super.onPause();
    }

    private void editControl(int key) {
        if (capturing) {
            setCapturing(false);
            refresh();
        }
        if (key == KeyEvent.KEYCODE_BUTTON_L2) chooseAxisSource(ControllerAxisMap.LT);
        else if (key == KeyEvent.KEYCODE_BUTTON_R2) chooseAxisSource(ControllerAxisMap.RT);
        else if (key == KeyEvent.KEYCODE_DPAD_UP) chooseDpadTarget(0);
        else if (key == KeyEvent.KEYCODE_DPAD_DOWN) chooseDpadTarget(1);
        else if (key == KeyEvent.KEYCODE_DPAD_LEFT) chooseDpadTarget(2);
        else if (key == KeyEvent.KEYCODE_DPAD_RIGHT) chooseDpadTarget(3);
        else if (ControllerButtonMap.isRemappableSource(key)) chooseTarget(key);
    }

    protected void selectSingleConnectedController() {
        Map<String, String> connected = connectedControllers();
        // Several controllers: wait for a button press or a choice to pick one
        if (connected.size() == 1) selectModel(connected.entrySet().iterator().next());
    }

    /**
     * The connected controller models with their names. Also those only Nightjar's USB driver reads, such as a Steam Controller:
     * Android sends this page none of their buttons.
     */
    private Map<String, String> connectedControllers() {
        Map<String, String> found = new java.util.LinkedHashMap<>();
        String steamController = ControllerButtonMap.deviceKey(SteamController2026Driver.VALVE_VENDOR_ID,
                SteamController2026Driver.PRODUCT_ID_BLE, null);
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            // Android sees a Bluetooth Steam Controller as a mouse and keyboard; the stream reads it over Bluetooth itself.
            if (SteamControllerBleManager.isSteamControllerInputDevice(device)) {
                found.put(steamController, nameOrDefault(device.getName()));
                continue;
            }
            if (device == null || device.isVirtual() ||
                    (device.getSources() & InputDevice.SOURCE_GAMEPAD) != InputDevice.SOURCE_GAMEPAD) {
                continue;
            }
            found.put(ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), device.getName()),
                    nameOrDefault(device.getName()));
        }
        String overBluetooth = SteamControllerBleManager.connectedName(this);
        if (overBluetooth != null) found.putIfAbsent(steamController, nameOrDefault(overBluetooth));
        android.hardware.usb.UsbManager usb = (android.hardware.usb.UsbManager) getSystemService(USB_SERVICE);
        if (usb == null || usb.getDeviceList().isEmpty()) return found;
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(this);
        for (android.hardware.usb.UsbDevice device : usb.getDeviceList().values()) {
            if (!com.limelight.binding.input.driver.UsbDriverService.shouldClaimDevice(this, device, config)) continue;
            found.putIfAbsent(ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), null),
                    nameOrDefault(device.getProductName()));
        }
        return found;
    }

    /** The connected controllers, those the PC or game has remaps for already, and those with a main mapping. */
    private Map<String, String> knownControllers() {
        Map<String, String> known = connectedControllers();
        if (scope != null) ControllerMapLayers.names(this, scope).forEach(known::putIfAbsent);
        ControllerMapLayers.mainNames(this).forEach((key, name) -> known.putIfAbsent(key, name != null ? name : nameOfModel(key)));
        return known;
    }

    /** What to call a model whose name was not kept: the name in its key, else its USB numbers. */
    private String nameOfModel(String key) {
        String[] parts = key.split(":", 2);
        if (parts.length < 2 || parts[1].isEmpty()) return nameOrDefault(null);
        return parts[0].equals("name") ? parts[1] : nameOrDefault(null) + " (" + parts[1] + ")";
    }

    private String nameOrDefault(String name) {
        return name == null || name.trim().isEmpty() ? getString(R.string.controller_mapping_unnamed) : name.trim();
    }

    private void selectModel(Map.Entry<String, String> controller) {
        previewId = Integer.MIN_VALUE;
        deviceKey = controller.getKey();
        deviceName = controller.getValue();
        reloadMaps();
    }

    private void chooseDevice() {
        java.util.List<Map.Entry<String, String>> known = new java.util.ArrayList<>(knownControllers().entrySet());
        String[] names = new String[known.size()];
        int selected = -1;
        for (int i = 0; i < names.length; i++) {
            names[i] = known.get(i).getValue();
            if (known.get(i).getKey().equals(deviceKey)) selected = i;
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.controller_mapping_choose_device)
                .setSingleChoiceItems(names, selected, (dialog, which) -> {
                    setCapturing(false);
                    selectModel(known.get(which));
                    refresh();
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    protected void select(int vendorId, int productId, String name) {
        previewId = Integer.MIN_VALUE;
        deviceName = nameOrDefault(name);
        deviceKey = ControllerButtonMap.deviceKey(vendorId, productId, name);
        reloadMaps();
    }

    private void saveMain() {
        map.save(this, deviceKey);
        axisMap.save(this, deviceKey);
        ControllerMapLayers.rememberName(this, deviceKey, deviceName);
    }

    private void reloadMaps() {
        merged = ControllerMapLayers.forStream(this, scope, deviceKey);
        map = merged.buttons;
        axisMap = merged.axes;
        if (scope != null) {
            own = ControllerMapLayers.layer(this, scope, deviceKey);
            under = ControllerMapLayers.under(this, scope, deviceKey);
        }
    }

    /** Remaps a control for this PC or game only; {@code null} follows the layers under it again. */
    private void remap(String control, Integer value) {
        own.set(control, value);
        ControllerMapLayers.save(this, scope, deviceKey, deviceName, own);
        reloadMaps();
        refresh();
    }

    /** The first choice for a control of a PC or game: what it does when nothing is set here. */
    private String inherit(String control, String does) {
        return getString(R.string.controller_remaps_inherit, getString(under.layer(control) == ControllerMapLayers.PC ?
                R.string.controller_remaps_from_pc : R.string.settings_from_main), does);
    }

    private void refresh() {
        studio.showMappings(deviceKey);
        studio.setEditor(deviceKey == null ? null : this::editControl);
        rebuild();
        com.limelight.ui.SubPageFocus.apply(this, findViewById(R.id.page_content));
    }

    private void rebuild() {
        mappingList.removeAllViews();
        axisButton.setEnabled(deviceKey != null);
        listButton.setEnabled(deviceKey != null);
        deviceButton.setVisibility(knownControllers().size() > (deviceKey == null ? 0 : 1) ? View.VISIBLE : View.GONE);
        if (deviceKey == null) {
            deviceView.setText(R.string.controller_mapping_waiting);
            resetButton.setVisibility(View.GONE);
            mappingList.setVisibility(View.GONE);
            return;
        }
        deviceView.setText(deviceName);
        boolean nothingToReset = scope == null ? map.isEmpty() && axisMap.isEmpty() : own.isEmpty();
        resetButton.setVisibility(nothingToReset ? View.GONE : View.VISIBLE);
        mappingList.setVisibility(View.VISIBLE);
        if (scope != null) {
            listRemaps();
            return;
        }
        rows.choice(mappingList, getText(R.string.controller_connect_as), connectAsName(map.connectAs()), this::chooseConnectAs);
        if (!axisMap.isEmpty()) {
            rows.choice(mappingList, getText(R.string.controller_axes_title), getText(R.string.controller_axes_configured), this::chooseAxis);
        }
        if (map.entries().isEmpty()) {
            rows.row(mappingList, getText(R.string.controller_mapping_none), null, null);
            return;
        }
        for (Map.Entry<Integer, Integer> entry : map.entries().entrySet()) {
            int source = entry.getKey();
            rows.choice(mappingList, buttonName(source),
                    getString(R.string.controller_mapping_row, targetName(entry.getValue())), () -> chooseTarget(source));
        }
    }

    /** Every control a layer names: this PC's or game's own, the PC's under a game's, and the main mapping's. */
    private void listRemaps() {
        java.util.TreeSet<Integer> sources = new java.util.TreeSet<>();
        for (String control : merged.layers.keySet()) {
            if (control.charAt(0) == 'b') sources.add(Integer.parseInt(control.substring(1)));
        }
        for (int source : sources) {
            remapRow(ControllerMapLayers.button(source), buttonName(source), sentBy(map, source), () -> chooseTarget(source));
        }
        String[] names = getResources().getStringArray(R.array.controller_axes);
        for (int i = ControllerAxisMap.LX; i <= ControllerAxisMap.RT; i++) {
            int axis = i;
            remapRow(ControllerMapLayers.axis(i), names[i], axisSourceName(axisMap, i), () -> chooseAxisSource(axis));
        }
        for (int i = 0; i < ControllerAxisMap.DPAD_FLAGS.length; i++) {
            int direction = i;
            remapRow(ControllerMapLayers.dpad(i), names[6 + i], dpadTargetName(axisMap, i), () -> chooseDpadTarget(direction));
        }
        if (mappingList.getChildCount() == 0) {
            rows.row(mappingList, getText(R.string.controller_mapping_none), null, null);
        }
    }

    private void remapRow(String control, CharSequence name, CharSequence does, Runnable choose) {
        if (!merged.layers.containsKey(control)) return;
        View row = rows.choice(mappingList, name, does, choose);
        int layer = merged.layer(control);
        TextView from = row.findViewById(R.id.settings_note);
        from.setText(own.get(control) != null ? R.string.settings_custom : layer == ControllerMapLayers.PC ?
                R.string.controller_remaps_from_pc : R.string.settings_from_main);
        from.setVisibility(View.VISIBLE);
    }

    /** What {@code maps} makes of a button, in a PC's or game's remaps. */
    private String sentBy(ControllerButtonMap maps, int source) {
        int target = maps.map(source);
        return target == ControllerButtonMap.UNMAPPED ? getString(R.string.controller_remaps_default) : targetName(target);
    }

    private String axisSourceName(ControllerAxisMap axes, int destination) {
        int source = axes.source(destination);
        if (source < 0) return getString(R.string.controller_mapping_disabled);
        String name = getResources().getStringArray(R.array.controller_axes)[source];
        return axes.inverted(destination) ? getString(R.string.controller_axes_inverted, name) : name;
    }

    private String dpadTargetName(ControllerAxisMap axes, int direction) {
        for (int i = 0; i < ControllerAxisMap.DPAD_TARGETS.length; i++) {
            if (axes.dpadTarget(direction) == ControllerAxisMap.DPAD_TARGETS[i]) {
                return getResources().getStringArray(R.array.controller_dpad_targets)[i];
            }
        }
        return "";
    }

    /** Every button by name, for one that sends this page nothing: a USB driver's, or a back paddle Android does not report. */
    private void chooseButton() {
        if (deviceKey == null) return;
        int[] sources = ControllerButtonMap.sources(deviceKey);
        String[] names = new String[sources.length];
        for (int i = 0; i < names.length; i++) names[i] = buttonName(sources[i]);
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.controller_mapping_buttons)
                .setItems(names, (dialog, which) -> {
                    setCapturing(false);
                    refresh();
                    chooseTarget(sources[which]);
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private void chooseConnectAs() {
        if (deviceKey == null) return;
        byte[] choices = ControllerButtonMap.CONNECT_AS_CHOICES;
        CharSequence[] labels = new CharSequence[choices.length];
        int selected = 0;
        for (int i = 0; i < choices.length; i++) {
            labels[i] = connectAsName(choices[i]);
            if (choices[i] == map.connectAs()) selected = i;
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.controller_connect_as)
                .setSingleChoiceItems(labels, selected, (dialog, which) -> {
                    map.setConnectAs(choices[which]);
                    saveMain(); refresh(); dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private String connectAsName(byte type) {
        switch (type) {
            // An Xbox pad has no motion or touchpad, so a pad pinned as Xbox leaves them out
            case ControllerButtonMap.CONNECT_AS_XBOX: return getString(R.string.controller_connect_as_xbox_summary);
            case ControllerButtonMap.CONNECT_AS_PLAYSTATION: return getString(R.string.controller_connect_as_playstation);
            case ControllerButtonMap.CONNECT_AS_NINTENDO: return getString(R.string.controller_connect_as_nintendo);
            case ControllerButtonMap.CONNECT_AS_STEAM: return getString(R.string.controller_connect_as_steam);
            default: return getString(R.string.controller_connect_as_automatic);
        }
    }

    private void chooseAxis() {
        if (deviceKey == null) return;
        String[] names = getResources().getStringArray(R.array.controller_axes);
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(R.string.controller_axes_title)
                .setItems(names, (dialog, which) -> {
                    if (which < 6) chooseAxisSource(which);
                    else chooseDpadTarget(which - 6);
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private void chooseAxisSource(int destination) {
        String[] names = getResources().getStringArray(R.array.controller_axes);
        boolean stick = destination < 4;
        int first = stick ? 0 : 4, count = stick ? 4 : 2;
        String[] choices = new String[1 + count * (stick ? 2 : 1)];
        choices[0] = getString(R.string.controller_mapping_disabled);
        int selected = 0;
        for (int i = 0; i < count; i++) {
            choices[1 + i] = names[first + i];
            if (stick) choices[1 + count + i] = getString(R.string.controller_axes_inverted, names[first + i]);
            if (axisMap.source(destination) == first + i) selected = 1 + i + (axisMap.inverted(destination) ? count : 0);
        }
        if (scope != null) {
            String control = ControllerMapLayers.axis(destination);
            chooseRemap(getString(R.string.controller_axes_source, names[destination]), control,
                    inherit(control, axisSourceName(under.axes, destination)), choices, selected, which -> {
                        int source = first + 1 + (which - 1) % count;
                        return which == 0 ? 0 : which > count ? -source : source;
                    });
            return;
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.controller_axes_source, names[destination]))
                .setSingleChoiceItems(choices, selected, (dialog, which) -> {
                    axisMap.setAxis(destination, which == 0 ? -1 : first + (which - 1) % count, which > count);
                    saveMain(); refresh(); dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private void chooseDpadTarget(int direction) {
        String[] labels = getResources().getStringArray(R.array.controller_dpad_targets);
        int selected = 0;
        for (int i = 0; i < ControllerAxisMap.DPAD_TARGETS.length; i++)
            if (axisMap.dpadTarget(direction) == ControllerAxisMap.DPAD_TARGETS[i]) selected = i;
        if (scope != null) {
            String control = ControllerMapLayers.dpad(direction);
            chooseRemap(getResources().getStringArray(R.array.controller_axes)[direction + 6], control,
                    inherit(control, dpadTargetName(under.axes, direction)), labels, selected,
                    which -> ControllerAxisMap.DPAD_TARGETS[which]);
            return;
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(getResources().getStringArray(R.array.controller_axes)[direction + 6])
                .setSingleChoiceItems(labels, selected, (dialog, which) -> {
                    axisMap.setDpad(direction, ControllerAxisMap.DPAD_TARGETS[which]);
                    saveMain(); refresh(); dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    /** A PC's or game's choice for one control: to follow the layers under it, or one of {@code choices}. */
    private void chooseRemap(CharSequence title, String control, String inherit, CharSequence[] choices, int selected,
                             java.util.function.IntUnaryOperator valueOf) {
        CharSequence[] items = new CharSequence[choices.length + 1];
        items[0] = inherit;
        System.arraycopy(choices, 0, items, 1, choices.length);
        UiHelper.showDialog(this, new NavigationDialogBuilder(this).setTitle(title)
                .setSingleChoiceItems(items, own.get(control) == null ? 0 : selected + 1, (dialog, which) -> {
                    remap(control, which == 0 ? null : valueOf.applyAsInt(which - 1));
                    dialog.dismiss();
                }).setNegativeButton(android.R.string.cancel, null).create());
    }

    private static boolean isControllerEvent(KeyEvent event) {
        int source = event.getSource();
        if ((source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) {
            return true;
        }
        InputDevice dev = event.getDevice();
        return dev != null &&
                ((dev.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                        (dev.getSources() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK) &&
                ControllerButtonMap.isScanCodeSource(
                        ControllerButtonMap.sourceForKey(event.getKeyCode(), event.getScanCode()));
    }

    private boolean selectForPreview(InputDevice device, boolean pressed) {
        if (device == null || device.isVirtual()) return false;
        if (device.getId() == previewId) return true;
        // A second controller's stick drift must never switch which model gets edited.
        if (!pressed && previewId != Integer.MIN_VALUE) return false;
        String key = ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), device.getName());
        if (!key.equals(deviceKey)) {
            if (!pressed) return false;
            select(device.getVendorId(), device.getProductId(), device.getName());
            refresh();
        }
        previewId = device.getId();
        return true;
    }

    @Override public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        if (!capturing && event.isFromSource(InputDevice.SOURCE_JOYSTICK) &&
                selectForPreview(event.getDevice(), false)) {
            studio.observe(event);
        }
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if ((event.getFlags() & KeyEvent.FLAG_FALLBACK) != 0) {
            return capturing || super.dispatchKeyEvent(event);
        }
        int source = ControllerButtonMap.sourceForKey(event.getKeyCode(), event.getScanCode());
        boolean chooseDevice = event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0 &&
                ControllerButtonMap.isRemappableSource(source) && source != KeyEvent.KEYCODE_BUTTON_A &&
                source != KeyEvent.KEYCODE_BUTTON_B;
        if (!capturing && isControllerEvent(event) && selectForPreview(event.getDevice(), chooseDevice)) {
            studio.observe(event);
        }
        if (capturing && (event.getKeyCode() == KeyEvent.KEYCODE_BACK || event.getKeyCode() == KeyEvent.KEYCODE_ESCAPE)) {
            if (event.getAction() == KeyEvent.ACTION_UP) {
                setCapturing(false);
                refresh();
            }
            return true;
        }
        if (!capturing || !isControllerEvent(event) || !ControllerButtonMap.isRemappableSource(source)) {
            return super.dispatchKeyEvent(event);
        }
        // Act on release so the press cannot leak into the dialog that opens next
        if (event.getAction() == KeyEvent.ACTION_UP) {
            setCapturing(false);
            InputDevice device = event.getDevice();
            if (device != null) {
                select(device.getVendorId(), device.getProductId(), device.getName());
            }
            else {
                select(0, 0, null);
            }
            refresh();
            chooseTarget(source);
        }
        return true;
    }

    private void chooseRemapTarget(int source) {
        java.util.List<Integer> values = new java.util.ArrayList<>(java.util.Arrays.asList(
                ControllerMapLayers.OWN, ControllerButtonMap.DISABLED));
        for (int target : ControllerButtonMap.TARGETS) {
            if (target != source && target != ControllerButtonMap.DISABLED) values.add(target);
        }
        CharSequence[] labels = new CharSequence[values.size()];
        labels[0] = getString(R.string.controller_remaps_default);
        for (int i = 1; i < labels.length; i++) labels[i] = targetName(values.get(i));
        String control = ControllerMapLayers.button(source);
        chooseRemap(getString(R.string.controller_mapping_choose, buttonName(source)), control,
                inherit(control, sentBy(under.buttons, source)), labels, values.indexOf(own.get(control)), values::get);
    }

    private void chooseTarget(int source) {
        if (scope != null) {
            chooseRemapTarget(source);
            return;
        }
        // The button itself is offered once, as the default entry
        int[] targets = new int[ControllerButtonMap.TARGETS.length];
        int count = 0;
        for (int target : ControllerButtonMap.TARGETS) {
            if (target != source) {
                targets[count++] = target;
            }
        }
        CharSequence[] labels = new CharSequence[count + 1];
        labels[0] = getString(R.string.controller_mapping_default, buttonName(source));
        for (int i = 0; i < count; i++) {
            labels[i + 1] = targetName(targets[i]);
        }
        UiHelper.showDialog(this, new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.controller_mapping_choose, buttonName(source)))
                .setItems(labels, (dialog, which) -> {
                    if (which == 0) {
                        map.remove(source);
                    }
                    else {
                        map.put(source, targets[which - 1]);
                    }
                    saveMain();
                    refresh();
                })
                .setNegativeButton(android.R.string.cancel, null)
                .create());
    }

    private String targetName(int keyCode) {
        return keyCode == ControllerButtonMap.DISABLED ?
                getString(R.string.controller_mapping_disabled) : buttonName(keyCode);
    }

    private String buttonName(int keyCode) {
        int paddle = ControllerButtonMap.paddleNumber(deviceKey, keyCode);
        if (paddle != 0) return getString(R.string.controller_button_paddle, paddle);
        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_A: return "A";
            case KeyEvent.KEYCODE_BUTTON_B: return "B";
            case KeyEvent.KEYCODE_BUTTON_C: return "C";
            case KeyEvent.KEYCODE_BUTTON_X: return "X";
            case KeyEvent.KEYCODE_BUTTON_Y: return "Y";
            case KeyEvent.KEYCODE_BUTTON_Z: return "Z";
            case KeyEvent.KEYCODE_BUTTON_L1: return "LB";
            case KeyEvent.KEYCODE_BUTTON_R1: return "RB";
            case KeyEvent.KEYCODE_BUTTON_THUMBL: return getString(R.string.controller_button_left_stick);
            case KeyEvent.KEYCODE_BUTTON_THUMBR: return getString(R.string.controller_button_right_stick);
            case KeyEvent.KEYCODE_BUTTON_START: return getString(R.string.controller_button_start);
            case KeyEvent.KEYCODE_BUTTON_SELECT: return getString(R.string.controller_button_select);
            case KeyEvent.KEYCODE_BUTTON_MODE: return getString(R.string.controller_button_guide);
            case ControllerButtonMap.TARGET_TOUCHPAD: return getString(R.string.controller_button_touchpad);
            case KeyEvent.KEYCODE_MEDIA_RECORD:
            case ControllerButtonMap.TARGET_MISC: return getString(R.string.controller_button_misc);
            case ControllerButtonMap.TARGET_PADDLE1: return getString(R.string.controller_button_paddle, 1);
            case ControllerButtonMap.TARGET_PADDLE2: return getString(R.string.controller_button_paddle, 2);
            case ControllerButtonMap.TARGET_PADDLE3: return getString(R.string.controller_button_paddle, 3);
            case ControllerButtonMap.TARGET_PADDLE4: return getString(R.string.controller_button_paddle, 4);
            default:
                if (keyCode >= KeyEvent.KEYCODE_BUTTON_1 && keyCode <= KeyEvent.KEYCODE_BUTTON_16) {
                    return getString(R.string.controller_button_number, keyCode - KeyEvent.KEYCODE_BUTTON_1 + 1);
                }
                int scanCode = ControllerButtonMap.scanCodeOf(keyCode);
                if (scanCode != 0) {
                    switch (scanCode) {
                        case 306: return "C";
                        case 309: return "Z";
                        case 0x2c0: return "L4";
                        case 0x2c1: return "R4";
                        default:
                            return getString(R.string.controller_button_scan,
                                    String.format(java.util.Locale.ROOT, "0x%x", scanCode));
                    }
                }
                return KeyEvent.keyCodeToString(keyCode);
        }
    }
}
