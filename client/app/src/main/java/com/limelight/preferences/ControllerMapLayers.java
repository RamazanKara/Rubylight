package com.limelight.preferences;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;

import com.limelight.LimeLog;
import com.limelight.backup.ClientBackupManager;
import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.NightjarPolicyJni;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * A PC's and a game's controller remaps over the main ones ({@link ControllerButtonMap}, {@link ControllerAxisMap}). Each control
 * is decided alone, as {@code nightjar_policy::controller::map_layers} does on both apps: a layer holds only what differs, and the
 * rest follows the PC, then the main mapping. Connect as, the dead zones and motion stay the main mapping's.
 *
 * <p>Stored beside {@link AppStreamSettings}, under the PC's UUID and the same keys for its games, as JSON: controller model, then
 * control, then value. {@code b<n>} is a button's source, {@code a<n>} an output axis and {@code d<n>} a D-pad direction, numbered
 * as in the main maps. A button holds its target, 0 for nothing or {@code "own"} for its normal function; an axis its source, one
 * up and negative when inverted, and 0 for none; a direction the flag it sends. What this version does not know is passed over and
 * kept.
 */
public final class ControllerMapLayers {
    static final String PREFERENCES = "ControllerMapLayers";

    /** Beside the PCs' UUIDs: the names of the controllers with a main mapping, by model. No scope. */
    private static final String NAMES = "names";

    /** The value of a control that has its normal function, also where a layer under it remaps it. */
    public static final int OWN = ControllerButtonMap.UNMAPPED;

    /** The layers' places, from the bottom. */
    static final int MAIN = 0, PC = 1, GAME = 2;

    private static final String OWN_WORD = "own";
    /** The controller's name, for the list while it is not connected. No control. */
    private static final String NAME = "name";

    private static final String EXTRA_PC = "controller.scope.pc", EXTRA_GAME = "controller.scope.game",
            EXTRA_APP_UUID = "controller.scope.app_uuid", EXTRA_STABLE_ID = "controller.scope.app_stable_id",
            EXTRA_APP_ID = "controller.scope.app_id";

    private ControllerMapLayers() {}

    /** The PC or the game remaps belong to. */
    public static final class Scope {
        final String pcUuid;
        final boolean game;
        private final String appUuid, stableId;
        private final int appId;

        private Scope(String pcUuid, boolean game, String appUuid, String stableId, int appId) {
            this.pcUuid = pcUuid;
            this.game = game;
            this.appUuid = appUuid;
            this.stableId = stableId;
            this.appId = appId;
        }

        public static Scope pc(String pcUuid) {
            return pcUuid == null ? null : new Scope(pcUuid, false, null, null, 0);
        }

        /** Identified like the game's stream values: {@link AppStreamSettings#raw(Context, String, String, String, int)}. */
        public static Scope game(String pcUuid, String appUuid, String stableId, int appId) {
            return pcUuid == null ? null : new Scope(pcUuid, true, appUuid, stableId, appId);
        }

        public static Scope of(String pcUuid, NvApp app) {
            return game(pcUuid, AppStreamSettings.profileUuid(app), AppStreamSettings.profileStableId(app),
                    AppStreamSettings.profileId(app));
        }

        /**
         * The game a stream of {@code app} plays: Resume and Running Game stand for the one {@code pc} runs. Others stand
         * for themselves, as in nightjar_policy's {@code App::played}. A shortcut that has the running game's number alone
         * gets its UUID here: the PC may have given the number to another game since. Only the remaps do, the game's
         * stream values stay those of the number.
         */
        public static Scope played(String pcUuid, NvApp app, ComputerDetails pc) {
            int runningId = pc == null ? 0 : pc.runningGameId;
            String runningUuid = pc == null ? null : pc.runningGameUuid;
            boolean standsIn = app.getControl() == NvApp.Control.RESUME || app.getControl() == NvApp.Control.RUNNING_GAME
                    || app.getControl() == NvApp.Control.NONE && AppStreamSettings.profileUuid(app).isEmpty()
                    && app.matchesRunningApp(runningId, runningUuid);
            return standsIn && runningId != 0 && app.getRole() == NvApp.Role.STREAM
                    ? game(pcUuid, runningUuid, null, runningId) : of(pcUuid, app);
        }

        void putInto(Intent intent) {
            intent.putExtra(EXTRA_PC, pcUuid).putExtra(EXTRA_GAME, game).putExtra(EXTRA_APP_UUID, appUuid)
                    .putExtra(EXTRA_STABLE_ID, stableId).putExtra(EXTRA_APP_ID, appId);
        }

        static Scope from(Intent intent) {
            String pc = intent.getStringExtra(EXTRA_PC);
            return intent.getBooleanExtra(EXTRA_GAME, false) ? game(pc, intent.getStringExtra(EXTRA_APP_UUID),
                    intent.getStringExtra(EXTRA_STABLE_ID), intent.getIntExtra(EXTRA_APP_ID, 0)) : pc(pc);
        }

        /** Whether {@code other} is the same PC or game. */
        public boolean sameAs(Scope other) {
            return other != null && game == other.game && appId == other.appId && pcUuid.equals(other.pcUuid)
                    && java.util.Objects.equals(appUuid, other.appUuid) && java.util.Objects.equals(stableId, other.stableId);
        }

        private String storedKey(SharedPreferences prefs) {
            return game ? AppStreamSettings.storedKey(prefs, pcUuid, appUuid, stableId, appId) : pcUuid;
        }

        private List<String> keys() {
            return game ? AppStreamSettings.keys(pcUuid, appUuid == null || appUuid.isEmpty() ? stableId : appUuid, appId)
                    : Collections.singletonList(pcUuid);
        }
    }

    /** What a controller model plays with, and which layer says so for each control one of them names. */
    public static final class Maps {
        public final ControllerButtonMap buttons;
        public final ControllerAxisMap axes;
        final Map<String, Integer> layers = new HashMap<>();

        private Maps(ControllerButtonMap buttons, ControllerAxisMap axes) {
            this.buttons = buttons;
            this.axes = axes;
        }

        /** The place of the layer that decides {@code control}; {@link #MAIN} also where none names it. */
        int layer(String control) {
            Integer layer = layers.get(control);
            return layer == null ? MAIN : layer;
        }
    }

    /** What one PC or game changes for one controller model. */
    static final class Layer {
        private final JSONObject controls;

        private Layer(JSONObject controls) {
            this.controls = controls;
        }

        /** Whether it changes nothing. */
        boolean isEmpty() {
            return controls.length() == (controls.has(NAME) ? 1 : 0);
        }

        /** What it says of {@code control}; null where it follows the layers under it. */
        Integer get(String control) {
            Object value = controls.opt(control);
            int number;
            if (OWN_WORD.equals(value)) number = OWN;
            else if (value instanceof Integer && (Integer) value != OWN) number = (Integer) value;
            else return null;
            try {
                ControllerMapLayers.set(new Maps(new ControllerButtonMap(), new ControllerAxisMap()), control, number);
                return number;
            } catch (IllegalArgumentException unknown) {
                return null;
            }
        }

        /** {@code null} follows the layers under it again. */
        void set(String control, Integer value) {
            try {
                if (value == null) controls.remove(control);
                else controls.put(control, value == OWN ? OWN_WORD : value);
            } catch (JSONException e) {
                throw new IllegalStateException(e);
            }
        }

        /** Follows the layers under it for every control. */
        void clear() {
            for (String control : keys(controls)) controls.remove(control);
        }

        /** The controls this version knows. */
        Map<String, Integer> known() {
            Map<String, Integer> known = new LinkedHashMap<>();
            for (String control : keys(controls)) {
                Integer value = get(control);
                if (value != null) known.put(control, value);
            }
            return known;
        }
    }

    private static List<String> keys(JSONObject object) {
        List<String> keys = new ArrayList<>();
        for (Iterator<String> each = object.keys(); each.hasNext(); ) keys.add(each.next());
        return keys;
    }

    static String button(int source) { return "b" + source; }
    static String axis(int destination) { return "a" + destination; }
    static String dpad(int direction) { return "d" + direction; }

    /** An axis map's source as a layer stores it. */
    static int axisValue(ControllerAxisMap axes, int destination) {
        int source = axes.source(destination) + 1;
        return axes.inverted(destination) ? -source : source;
    }

    /** Sets one control; throws where the control or its value is unknown. */
    private static void set(Maps maps, String control, int value) {
        if (control.length() < 2) throw new IllegalArgumentException("No control");
        int number = Integer.parseInt(control.substring(1));
        if (!control.substring(1).equals(Integer.toString(number))) throw new IllegalArgumentException("No control");
        boolean own = value == OWN;
        switch (control.charAt(0)) {
            case 'b':
                if (!ControllerButtonMap.isRemappableSource(number)) throw new IllegalArgumentException("Unknown button");
                if (own) maps.buttons.remove(number);
                else maps.buttons.put(number, value);
                break;
            case 'a':
                maps.axes.setAxis(number, own ? number : Math.abs(value) - 1, !own && value < 0);
                break;
            case 'd':
                if (number < 0 || number >= ControllerAxisMap.DPAD_FLAGS.length) throw new IllegalArgumentException("Unknown direction");
                maps.axes.setDpad(number, own ? ControllerAxisMap.DPAD_FLAGS[number] : value);
                break;
            default:
                throw new IllegalArgumentException("Unknown control");
        }
    }

    static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    /** An empty value is a reset game's, see {@link #store}. */
    private static JSONObject read(String stored) {
        try {
            return stored == null || stored.isEmpty() ? new JSONObject() : new JSONObject(stored);
        } catch (JSONException e) {
            LimeLog.warning("Controller remaps could not be read: " + e.getMessage());
            return new JSONObject();
        }
    }

    /** The scope's remaps by controller model. */
    private static JSONObject models(Context context, Scope scope) {
        SharedPreferences prefs = prefs(context);
        String key = scope == null ? null : scope.storedKey(prefs);
        return read(key == null ? null : prefs.getString(key, null));
    }

    /** The scope's own layer for the model, empty when it has none. */
    static Layer layer(Context context, Scope scope, String deviceKey) {
        JSONObject controls = models(context, scope).optJSONObject(deviceKey);
        return new Layer(controls == null ? new JSONObject() : controls);
    }

    /** Saves the scope's own layer for the model, and forgets one that changes nothing. */
    static void save(Context context, Scope scope, String deviceKey, String name, Layer layer) {
        JSONObject models = models(context, scope);
        try {
            if (layer.isEmpty()) models.remove(deviceKey);
            else models.put(deviceKey, layer.controls.put(NAME, name));
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        store(context, scope, models);
    }

    /** Forgets all of the scope's own remaps. */
    static void clear(Context context, Scope scope) {
        store(context, scope, new JSONObject());
    }

    /** All that is stored for the scope, also that it was reset, for {@link #restore}. */
    static String snapshot(Context context, Scope scope) {
        SharedPreferences prefs = prefs(context);
        JSONObject entries = new JSONObject();
        try {
            for (String key : scope.keys()) entries.putOpt(key, prefs.getString(key, null));
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        return entries.toString();
    }

    /** Puts back what {@link #snapshot} took, and nothing else. */
    static void restore(Context context, Scope scope, String snapshot) {
        JSONObject entries = read(snapshot);
        SharedPreferences.Editor editor = prefs(context).edit();
        for (String key : scope.keys()) {
            if (entries.has(key)) editor.putString(key, entries.optString(key));
            else editor.remove(key);
        }
        editor.apply();
        ClientBackupManager.scheduleAutoSyncIfEnabled(context);
    }

    /**
     * Whether a number alone has remaps that could be this game's from an earlier cover: nothing says which game they
     * belong to until {@link AppStreamSettings#adoptIdOnly} sees that cover again. A reset has to count for them too.
     */
    static boolean mayReturn(Context context, Scope scope) {
        if (scope == null || !scope.game) return false;
        String games = scope.pcUuid + "/uuid:", numbers = scope.pcUuid + "/id:";
        SharedPreferences prefs = prefs(context);
        String own = scope.keys().isEmpty() ? "" : scope.keys().get(0);
        if (!own.startsWith(games) || prefs.contains(own)) return false;
        java.util.Set<Object> known = new java.util.HashSet<>();
        Map<String, ?> all = prefs.getAll();
        for (Map.Entry<String, ?> entry : all.entrySet()) {
            if (entry.getKey().startsWith(games)) known.add(entry.getValue());
        }
        for (Map.Entry<String, ?> entry : all.entrySet()) {
            if (entry.getKey().startsWith(numbers) && !known.contains(entry.getValue())) return true;
        }
        return false;
    }

    private static void store(Context context, Scope scope, JSONObject models) {
        SharedPreferences.Editor editor = prefs(context).edit();
        for (String key : scope.keys()) {
            // As in AppStreamSettings#save: an old ID's entry may stay, and the empty UUID entry says the game was reset.
            // Also without a UUID entry so far: the remaps may be under the old ID alone.
            if (models.length() != 0) editor.putString(key, models.toString());
            else if (key.startsWith(scope.pcUuid + "/uuid:")) editor.putString(key, "");
            else editor.remove(key);
        }
        editor.apply();
        ClientBackupManager.scheduleAutoSyncIfEnabled(context);
    }

    /** Whether the PC or game itself changes anything for any controller. */
    public static boolean remaps(Context context, Scope scope) {
        return !names(context, scope).isEmpty();
    }

    /** The controllers the scope itself changes something for, with their names. */
    static Map<String, String> names(Context context, Scope scope) {
        JSONObject models = models(context, scope);
        Map<String, String> names = new LinkedHashMap<>();
        for (String key : keys(models)) {
            JSONObject controls = models.optJSONObject(key);
            if (controls != null && !new Layer(controls).isEmpty()) names.put(key, controls.optString(NAME, key));
        }
        return names;
    }

    /** Keeps the name of a controller whose main mapping was saved, for the list while it is not connected. */
    static void rememberName(Context context, String deviceKey, String name) {
        SharedPreferences prefs = prefs(context);
        JSONObject names = read(prefs.getString(NAMES, null));
        if (name == null || name.equals(names.optString(deviceKey))) return;
        try {
            prefs.edit().putString(NAMES, names.put(deviceKey, name).toString()).apply();
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    /**
     * The controllers that have a main mapping, with their names. One saved before names were kept has the name a PC or game
     * knows it by, else null.
     */
    static Map<String, String> mainNames(Context context) {
        java.util.Set<String> models = new java.util.TreeSet<>(ControllerButtonMap.savedModels(context));
        for (String key : ControllerAxisMap.savedModels(context)) {
            if (!ControllerAxisMap.load(context, key).isEmpty()) models.add(key);
        }
        SharedPreferences prefs = prefs(context);
        JSONObject names = read(prefs.getString(NAMES, null));
        Map<String, String> found = new LinkedHashMap<>();
        for (String key : models) {
            String name = names.optString(key, "");
            for (Object stored : name.isEmpty() ? prefs.getAll().values() : Collections.emptyList()) {
                JSONObject controls = stored instanceof String ? read((String) stored).optJSONObject(key) : null;
                if (controls != null && name.isEmpty()) name = controls.optString(NAME, "");
            }
            found.put(key, name.isEmpty() ? null : name);
        }
        return found;
    }

    /** What controllers of the model play with in a stream of {@code scope}; null is the main mapping alone. */
    public static Maps forStream(Context context, Scope scope, String deviceKey) {
        if (scope == null) return main(context, deviceKey);
        Layer pc = layer(context, Scope.pc(scope.pcUuid), deviceKey);
        return resolve(context, deviceKey, pc, scope.game ? layer(context, scope, deviceKey) : null);
    }

    /** What they do in {@code scope} where its own layer says nothing. */
    static Maps under(Context context, Scope scope, String deviceKey) {
        return forStream(context, scope.game ? Scope.pc(scope.pcUuid) : null, deviceKey);
    }

    private static Maps main(Context context, String deviceKey) {
        Maps main = new Maps(ControllerButtonMap.load(context, deviceKey), ControllerAxisMap.load(context, deviceKey));
        for (String control : mainLayer(main).keySet()) main.layers.put(control, MAIN);
        return main;
    }

    private static Maps resolve(Context context, String deviceKey, Layer pc, Layer game) {
        Maps main = main(context, deviceKey);
        Map<String, Integer> pcKnown = pc.known(), gameKnown = game == null ? Collections.emptyMap() : game.known();
        if (pcKnown.isEmpty() && gameKnown.isEmpty()) return main;
        List<Map<String, Integer>> layers = new ArrayList<>();
        layers.add(mainLayer(main));
        layers.add(pcKnown);
        layers.add(gameKnown);
        try {
            String answer = NightjarPolicyJni.controllerMapLayers(request(layers));
            JSONObject controls = answer == null ? null : new JSONObject(answer).optJSONObject("controls");
            if (controls == null) throw new JSONException("no answer: " + answer);
            Maps merged = new Maps(new ControllerButtonMap(deviceKey), new ControllerAxisMap());
            merged.buttons.setConnectAs(main.buttons.connectAs());
            for (String control : keys(controls)) {
                JSONObject said = controls.getJSONObject(control);
                set(merged, control, OWN_WORD.equals(said.get("to")) ? OWN : said.getInt("to"));
                merged.layers.put(control, said.getInt("layer"));
            }
            return merged;
        } catch (JSONException | IllegalArgumentException e) {
            LimeLog.warning("Controller remaps could not be combined, the main mapping applies: " + e.getMessage());
            return main;
        }
    }

    /** The main mapping as the bottom layer: only what it changes. */
    private static Map<String, Integer> mainLayer(Maps main) {
        Map<String, Integer> layer = new LinkedHashMap<>();
        for (Map.Entry<Integer, Integer> entry : main.buttons.entries().entrySet()) {
            layer.put(button(entry.getKey()), entry.getValue());
        }
        for (int i = ControllerAxisMap.LX; i <= ControllerAxisMap.RT; i++) {
            int value = axisValue(main.axes, i);
            if (value != i + 1) layer.put(axis(i), value);
        }
        for (int i = 0; i < ControllerAxisMap.DPAD_FLAGS.length; i++) {
            if (main.axes.dpadTarget(i) != ControllerAxisMap.DPAD_FLAGS[i]) layer.put(dpad(i), main.axes.dpadTarget(i));
        }
        return layer;
    }

    /** The request {@code protocol/android/src/controller_maps.rs} reads. Its names need no escaping: {@link #set} knows them. */
    static String request(List<Map<String, Integer>> layers) {
        StringBuilder json = new StringBuilder("{\"layers\":[");
        for (int i = 0; i < layers.size(); i++) {
            json.append(i == 0 ? "{" : ",{");
            String comma = "";
            for (Map.Entry<String, Integer> control : layers.get(i).entrySet()) {
                json.append(comma).append('"').append(control.getKey()).append("\":");
                if (control.getValue() == OWN) json.append('"').append(OWN_WORD).append('"');
                else json.append(control.getValue().intValue());
                comma = ",";
            }
            json.append('}');
        }
        return json.append("]}").toString();
    }

    /**
     * {@link ControllerButtonMap#worksOverUsbReports} of the model's main mapping and of every PC's and game's own: which of them
     * the next stream plays with is not known where a controller is taken over.
     */
    public static boolean allWorkOverUsbReports(Context context, String deviceKey) {
        if (!ControllerButtonMap.load(context, deviceKey).worksOverUsbReports()) return false;
        for (Object stored : prefs(context).getAll().values()) {
            JSONObject controls = stored instanceof String ? read((String) stored).optJSONObject(deviceKey) : null;
            if (controls == null) continue;
            Maps own = new Maps(new ControllerButtonMap(deviceKey), new ControllerAxisMap());
            for (Map.Entry<String, Integer> control : new Layer(controls).known().entrySet()) {
                set(own, control.getKey(), control.getValue());
            }
            if (!own.buttons.worksOverUsbReports()) return false;
        }
        return true;
    }

    /** Forgets the PC's own remaps and its games'. */
    public static void forget(Context context, String pcUuid) {
        if (pcUuid == null) return;
        SharedPreferences prefs = prefs(context);
        SharedPreferences.Editor editor = prefs.edit().remove(pcUuid);
        for (String key : prefs.getAll().keySet()) {
            if (key.startsWith(pcUuid + "/")) editor.remove(key);
        }
        editor.apply();
    }
}
