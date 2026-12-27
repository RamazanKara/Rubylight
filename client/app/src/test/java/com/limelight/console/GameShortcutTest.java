package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.content.IntentSender;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;

import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.R;
import com.limelight.ShortcutTrampoline;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowShortcutManager;
import org.robolectric.shadows.ShadowToast;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class, shadows = GameShortcutTest.Launcher.class)
public class GameShortcutTest {
    @Implements(ShortcutManager.class)
    public static class Launcher extends ShadowShortcutManager {
        static boolean takes, refuses;
        static ShortcutInfo asked;

        @Implementation
        protected boolean isRequestPinShortcutSupported() {
            return takes;
        }

        @Implementation
        protected boolean requestPinShortcut(ShortcutInfo shortcut, IntentSender result) {
            if (refuses) throw new IllegalStateException("not in front");
            asked = shortcut;
            return true;
        }
    }

    private Activity activity;
    private final ComputerDetails pc = new ComputerDetails();

    @Before
    public void open() {
        activity = Robolectric.buildActivity(Activity.class).setup().get();
        Launcher.takes = true;
        Launcher.refuses = false;
        Launcher.asked = null;
        pc.uuid = "5ede0e16-0000-4000-8000-000000000001";
        pc.name = "Desk";
    }

    private static NvApp game() {
        NvApp app = new NvApp("Palworld", 42, false);
        app.setAppUuid("7b1c0e16-0000-4000-8000-000000000002");
        return app;
    }

    @Test
    public void theLauncherGetsTheGameUnderItsNameAndStartsIt() {
        assertTrue(GameShortcut.offered(activity, pc));
        GameShortcut.create(activity, pc, game(), null);
        assertNotNull(Launcher.asked);
        assertEquals("Palworld", String.valueOf(Launcher.asked.getShortLabel()));
        Intent intent = Launcher.asked.getIntent();
        assertEquals(ShortcutTrampoline.class.getName(), intent.getComponent().getClassName());
        assertEquals(pc.uuid, intent.getStringExtra(AppView.UUID_EXTRA));
        // By the lasting id, so that a renumbered list still finds the game.
        assertEquals("7b1c0e16-0000-4000-8000-000000000002", intent.getStringExtra(Game.EXTRA_APP_UUID));
        assertEquals("42", intent.getStringExtra(Game.EXTRA_APP_ID));
    }

    @Test
    public void aLauncherWithoutShortcutsIsNotAskedAndARefusalIsTold() {
        Launcher.refuses = true;
        GameShortcut.create(activity, pc, game(), null);
        assertEquals(activity.getString(R.string.unable_to_pin_shortcut), ShadowToast.getTextOfLatestToast());
        Launcher.takes = false;
        assertFalse(GameShortcut.offered(activity, pc));
        assertFalse(GameShortcut.offered(activity, null));
    }
}
