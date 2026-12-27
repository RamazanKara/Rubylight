package com.limelight.console;

import android.content.Context;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.os.Build;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;

import java.util.Collections;

/** Create shortcut: asks the launcher to keep a game, which it then starts without Nightjar's own pages. */
final class GameShortcut {
    private GameShortcut() {
    }

    /** Whether the launcher in use takes shortcuts from apps. */
    static boolean offered(Context context, ComputerDetails pc) {
        if (pc == null || pc.uuid == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return false;
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        return manager != null && manager.isRequestPinShortcutSupported();
    }

    /** {@code source} is null for a game only the PC's own list has, which {@code app} then names in full. */
    static void create(Context context, ComputerDetails pc, NvApp app, ConsoleSnapshot.Source source) {
        boolean asked = false;
        try {
            asked = request(context, new KnownGames.Game(pc, app, 0, source));
        } catch (RuntimeException e) {
            LimeLog.warning("Create shortcut: the launcher refused: " + e);
        }
        if (!asked) Toast.makeText(context, R.string.unable_to_pin_shortcut, Toast.LENGTH_LONG).show();
    }

    private static boolean request(Context context, KnownGames.Game game) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O || !offered(context, game.pc)) return false;
        ShortcutManager manager = context.getSystemService(ShortcutManager.class);
        NvApp app = game.forShortcut(context);
        String id = ShortcutHelper.getShortcutIdForGame(game.pc, app), artKey = game.artKey(context);
        // One that was turned off with its PC or its game cannot be asked for again until it is back on.
        manager.enableShortcuts(Collections.singletonList(id));
        // The game's name alone: launchers show it under a small icon, and look covers up by it.
        return manager.requestPinShortcut(new ShortcutInfo.Builder(context, id)
                .setIntent(ServerHelper.createAppShortcutIntent(context, game.pc, app, artKey))
                .setShortLabel(game.title())
                .setLongLabel(game.title())
                .setIcon(ShortcutHelper.gameIcon(context, new DiskAssetLoader(context).getFile(game.pc.uuid, artKey)))
                .build(), null);
    }
}
