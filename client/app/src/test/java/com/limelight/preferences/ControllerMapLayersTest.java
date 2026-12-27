package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.view.KeyEvent;

import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.input.ControllerPacket;

import org.json.JSONObject;
import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Collections;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/** A PC's and a game's controller remaps over the main ones: which layer decides, and where each is kept. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class ControllerMapLayersTest {
    private static final int A = KeyEvent.KEYCODE_BUTTON_A, B = KeyEvent.KEYCODE_BUTTON_B, X = KeyEvent.KEYCODE_BUTTON_X,
            Y = KeyEvent.KEYCODE_BUTTON_Y;
    /** Back paddle 1, as Android and the USB drivers' reports store it. */
    private static final int PADDLE = ControllerButtonMap.sourceForKey(0, 0x2c4);
    private static final String PAD = "usb:28de:1302", OTHER = "usb:045e:0b13";

    private final Application app = RuntimeEnvironment.getApplication();
    private final ControllerMapLayers.Scope pc = ControllerMapLayers.Scope.pc("pc-1");
    private final ControllerMapLayers.Scope game = ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 7);

    @After
    public void clear() {
        for (String name : new String[] {ControllerMapLayers.PREFERENCES, "ControllerButtonMaps", "ControllerAxisMaps",
                "AppStreamSettings"}) {
            app.getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    private void remap(ControllerMapLayers.Scope scope, String pad, String control, Integer value) {
        ControllerMapLayers.Layer layer = ControllerMapLayers.layer(app, scope, pad);
        layer.set(control, value);
        ControllerMapLayers.save(app, scope, pad, "Pad", layer);
    }

    private ControllerMapLayers.Maps play(ControllerMapLayers.Scope scope) {
        return ControllerMapLayers.forStream(app, scope, PAD);
    }

    @Test
    public void eachControlIsDecidedAloneByTheTopLayerThatNamesIt() {
        ControllerButtonMap main = new ControllerButtonMap();
        main.put(A, X);
        main.put(B, Y);
        main.put(PADDLE, A);
        main.setConnectAs(ControllerButtonMap.CONNECT_AS_PLAYSTATION);
        main.save(app, PAD);
        remap(pc, PAD, ControllerMapLayers.button(B), ControllerButtonMap.DISABLED);
        remap(pc, PAD, ControllerMapLayers.button(PADDLE), B);
        remap(game, PAD, ControllerMapLayers.button(A), ControllerMapLayers.OWN);
        remap(game, PAD, ControllerMapLayers.button(PADDLE), Y);

        ControllerMapLayers.Maps inGame = play(game);
        assertEquals("the game takes the main mapping back", ControllerButtonMap.UNMAPPED, inGame.buttons.map(A));
        assertEquals("the game follows the PC", ControllerButtonMap.DISABLED, inGame.buttons.map(B));
        assertEquals(Y, inGame.buttons.map(PADDLE));
        assertEquals("a USB report's paddle too", ControllerPacket.Y_FLAG,
                inGame.buttons.mapButtonFlags(ControllerPacket.PADDLE1_FLAG, false));
        assertEquals("Connect as stays the main mapping's", ControllerButtonMap.CONNECT_AS_PLAYSTATION, inGame.buttons.connectAs());
        assertEquals(ControllerMapLayers.GAME, inGame.layer(ControllerMapLayers.button(A)));
        assertEquals(ControllerMapLayers.PC, inGame.layer(ControllerMapLayers.button(B)));

        ControllerMapLayers.Maps onPc = play(pc);
        assertEquals(X, onPc.buttons.map(A));
        assertEquals(B, onPc.buttons.map(PADDLE));
        assertEquals(ControllerMapLayers.MAIN, onPc.layer(ControllerMapLayers.button(A)));

        ControllerMapLayers.Maps elsewhere = play(ControllerMapLayers.Scope.game("pc-2", "game-uuid", null, 7));
        assertEquals("another PC keeps the main mapping", main.serialize(), elsewhere.buttons.serialize());
        assertEquals(main.serialize(), play(null).buttons.serialize());
    }

    /** "Default button" for a paddle that only the main mapping changed. */
    @Test
    public void aPaddleGetsItsOwnFunctionBackForOneGame() {
        ControllerButtonMap main = new ControllerButtonMap();
        main.put(PADDLE, A);
        main.save(app, PAD);
        remap(game, PAD, ControllerMapLayers.button(PADDLE), ControllerMapLayers.OWN);
        assertEquals(ControllerPacket.PADDLE1_FLAG, play(game).buttons.mapButtonFlags(ControllerPacket.PADDLE1_FLAG, false));
        assertEquals(ControllerPacket.A_FLAG, play(pc).buttons.mapButtonFlags(ControllerPacket.PADDLE1_FLAG, false));
    }

    @Test
    public void sticksTriggersAndTheDpadAreLayeredToo() {
        ControllerAxisMap main = new ControllerAxisMap();
        main.setAxis(ControllerAxisMap.LX, ControllerAxisMap.RX, true);
        main.setAxis(ControllerAxisMap.LT, ControllerAxisMap.RT, false);
        main.setDpad(0, ControllerPacket.A_FLAG);
        main.save(app, PAD);
        remap(pc, PAD, ControllerMapLayers.axis(ControllerAxisMap.LT), 0);
        remap(game, PAD, ControllerMapLayers.axis(ControllerAxisMap.LX), ControllerMapLayers.OWN);
        remap(game, PAD, ControllerMapLayers.axis(ControllerAxisMap.RY), -(ControllerAxisMap.LY + 1));
        remap(game, PAD, ControllerMapLayers.dpad(0), ControllerMapLayers.OWN);
        remap(game, PAD, ControllerMapLayers.dpad(1), ControllerPacket.B_FLAG);

        ControllerAxisMap inGame = play(game).axes;
        assertEquals(ControllerAxisMap.LX, inGame.source(ControllerAxisMap.LX));
        assertFalse(inGame.inverted(ControllerAxisMap.LX));
        assertEquals("nothing", -1, inGame.source(ControllerAxisMap.LT));
        assertEquals(ControllerAxisMap.LY, inGame.source(ControllerAxisMap.RY));
        assertTrue(inGame.inverted(ControllerAxisMap.RY));
        assertEquals(ControllerPacket.UP_FLAG, inGame.dpadTarget(0));
        assertEquals(ControllerPacket.B_FLAG, inGame.dpadTarget(1));
        ControllerAxisMap onPc = play(pc).axes;
        assertEquals(ControllerAxisMap.RX, onPc.source(ControllerAxisMap.LX));
        assertTrue(onPc.inverted(ControllerAxisMap.LX));
        assertEquals(ControllerPacket.A_FLAG, onPc.dpadTarget(0));
    }

    /** A newer version's control or target neither stops the others nor is lost when this one saves. */
    @Test
    public void whatThisVersionDoesNotKnowIsPassedOverAndKept() throws Exception {
        ControllerMapLayers.prefs(app).edit().putString("pc-1",
                "{\"" + PAD + "\":{\"b96\":97,\"b97\":123456,\"z1\":3,\"a9\":1,\"b099\":96,\"d0\":\"later\",\"name\":\"Pad\"}}").commit();
        assertEquals("96:97", play(pc).buttons.serialize());
        remap(pc, PAD, ControllerMapLayers.button(X), Y);
        JSONObject kept = new JSONObject(ControllerMapLayers.prefs(app).getString("pc-1", null)).getJSONObject(PAD);
        assertEquals(123456, kept.getInt("b97"));
        assertEquals(3, kept.getInt("z1"));
        assertEquals("later", kept.getString("d0"));
        ControllerMapLayers.prefs(app).edit().putString("pc-1", "not json").commit();
        assertTrue(play(pc).buttons.isEmpty());
    }

    @Test
    public void aLayerThatChangesNothingIsForgotten() {
        assertFalse(ControllerMapLayers.remaps(app, game));
        remap(game, PAD, ControllerMapLayers.button(A), B);
        remap(game, OTHER, ControllerMapLayers.button(A), X);
        assertTrue(ControllerMapLayers.remaps(app, game));
        assertFalse("not the PC's", ControllerMapLayers.remaps(app, pc));
        remap(game, PAD, ControllerMapLayers.button(A), null);
        assertEquals(Collections.singletonMap(OTHER, "Pad"), ControllerMapLayers.names(app, game));
        ControllerMapLayers.clear(app, game);
        assertFalse(ControllerMapLayers.remaps(app, game));
        assertEquals("only that it was reset", Collections.singletonMap("pc-1/uuid:game-uuid", ""),
                ControllerMapLayers.prefs(app).getAll());
        remap(pc, PAD, ControllerMapLayers.button(A), B);
        ControllerMapLayers.clear(app, pc);
        assertFalse("a PC has one name", ControllerMapLayers.prefs(app).contains("pc-1"));
    }

    /** A new cover gives a library's game another ID, and the old one comes back with the old cover. */
    @Test
    public void aResetStaysWhenAnOldCoverReturns() {
        remap(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 4), PAD, ControllerMapLayers.button(A), B);
        ControllerMapLayers.clear(app, ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 5));
        assertTrue(play(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 4)).buttons.isEmpty());
        assertTrue(play(ControllerMapLayers.Scope.game("pc-1", "", "game-uuid", 4)).buttons.isEmpty());
    }

    /** The same for remaps that were only ever kept under the old ID: the reset has no UUID entry to empty. */
    @Test
    public void aResetStaysWhenTheRemapsAreUnderTheOldIdAlone() {
        ControllerMapLayers.Scope oldId = ControllerMapLayers.Scope.game("pc-1", "", null, 4);
        ControllerMapLayers.Scope newCover = ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 5);
        assertFalse(ControllerMapLayers.mayReturn(app, newCover));
        remap(oldId, PAD, ControllerMapLayers.button(A), B);
        assertTrue(ControllerMapLayers.mayReturn(app, newCover));
        assertFalse("a PC has one name", ControllerMapLayers.mayReturn(app, pc));

        String before = ControllerMapLayers.snapshot(app, newCover);
        ControllerMapLayers.clear(app, newCover);
        assertFalse("it was reset", ControllerMapLayers.mayReturn(app, newCover));
        AppStreamSettings.adoptIdOnly(app, "pc-1", "game-uuid", 4);
        assertTrue(play(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 4)).buttons.isEmpty());

        ControllerMapLayers.restore(app, newCover, before);
        AppStreamSettings.adoptIdOnly(app, "pc-1", "game-uuid", 4);
        assertEquals("the reset was taken back", B,
                play(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 4)).buttons.map(A));
        assertFalse("known as this game's", ControllerMapLayers.mayReturn(app,
                ControllerMapLayers.Scope.game("pc-1", "other-uuid", null, 6)));
    }

    /** A game keeps its remaps when its number changes, and one chosen by number is found by its UUID later. */
    @Test
    public void aGameIsFoundLikeItsStreamValues() {
        remap(game, PAD, ControllerMapLayers.button(A), B);
        assertEquals(B, play(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 8)).buttons.map(A));
        assertEquals(ControllerButtonMap.UNMAPPED,
                play(ControllerMapLayers.Scope.game("pc-1", "other-uuid", null, 9)).buttons.map(A));

        NvApp app7 = new NvApp("Racer", 7, false);
        app7.setAppUuid("game-uuid");
        assertEquals(B, play(ControllerMapLayers.Scope.of("pc-1", app7)).buttons.map(A));

        Intent intent = new Intent();
        game.putInto(intent);
        assertEquals(B, play(ControllerMapLayers.Scope.from(intent)).buttons.map(A));
        assertNull("the main settings name no PC", ControllerMapLayers.Scope.from(new Intent()));
    }

    private static ComputerDetails running(int id, String uuid) {
        ComputerDetails computer = new ComputerDetails();
        computer.runningGameId = id;
        computer.runningGameUuid = uuid;
        return computer;
    }

    /** A shortcut's bare number may have been another game's before: the UUID the PC runs it under decides. */
    @Test
    public void aShortcutsNumberPlaysWithTheRemapsOfTheGameThePcRunsUnderIt() {
        remap(ControllerMapLayers.Scope.game("pc-1", "old-uuid", null, 7), PAD, ControllerMapLayers.button(A), X);
        remap(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 9), PAD, ControllerMapLayers.button(A), B);
        NvApp number = new NvApp("app", 7, false);
        assertEquals(X, play(ControllerMapLayers.Scope.played("pc-1", number, null)).buttons.map(A));
        assertEquals(X, play(ControllerMapLayers.Scope.played("pc-1", number, running(7, ""))).buttons.map(A));
        assertEquals(X, play(ControllerMapLayers.Scope.played("pc-1", number, running(8, "game-uuid"))).buttons.map(A));
        assertEquals(B, play(ControllerMapLayers.Scope.played("pc-1", number, running(7, "game-uuid"))).buttons.map(A));
    }

    /** Resume and Running Game play the game the PC runs, with its remaps and not those kept under the tile. */
    @Test
    public void aTileForTheRunningGamePlaysWithThatGamesRemaps() {
        remap(game, PAD, ControllerMapLayers.button(A), B);
        NvApp.Control[] control = {NvApp.Control.NONE};
        NvApp tile = new NvApp("Resume", 99, false) {
            @Override public Control getControl() { return control[0]; }
        };
        tile.setAppUuid("tile-uuid");
        assertEquals(ControllerButtonMap.UNMAPPED,
                play(ControllerMapLayers.Scope.played("pc-1", tile, running(7, "game-uuid"))).buttons.map(A));
        for (NvApp.Control standsIn : new NvApp.Control[] {NvApp.Control.RESUME, NvApp.Control.RUNNING_GAME}) {
            control[0] = standsIn;
            assertEquals(B, play(ControllerMapLayers.Scope.played("pc-1", tile, running(7, "game-uuid"))).buttons.map(A));
            assertEquals("nothing runs", ControllerButtonMap.UNMAPPED,
                    play(ControllerMapLayers.Scope.played("pc-1", tile, running(0, null))).buttons.map(A));
        }
        assertEquals("a PC that has not answered", ControllerButtonMap.UNMAPPED,
                play(ControllerMapLayers.Scope.played("pc-1", tile, null)).buttons.map(A));
        assertTrue(game.sameAs(ControllerMapLayers.Scope.game("pc-1", "game-uuid", null, 7)));
        assertFalse(game.sameAs(pc));
        assertFalse(game.sameAs(ControllerMapLayers.Scope.game("pc-1", "other-uuid", null, 7)));
    }

    /**
     * Remaps saved under a game's number alone move to its UUID with its stream values. A game that was reset, or has
     * remaps of its own, does not get the number's back.
     */
    @Test
    public void remapsUnderANumberAloneMoveToTheGamesUuidUnlessItWasReset() {
        ControllerMapLayers.Scope byNumber = ControllerMapLayers.Scope.game("pc-1", "", null, 7);
        remap(byNumber, PAD, ControllerMapLayers.button(A), B);
        assertEquals(ControllerButtonMap.UNMAPPED, play(game).buttons.map(A));
        AppStreamSettings.adoptIdOnly(app, "pc-1", "game-uuid", 7);
        assertEquals(B, play(game).buttons.map(A));

        remap(game, PAD, ControllerMapLayers.button(A), null);
        assertEquals(ControllerButtonMap.UNMAPPED, play(game).buttons.map(A));
        remap(byNumber, PAD, ControllerMapLayers.button(A), B);
        AppStreamSettings.adoptIdOnly(app, "pc-1", "game-uuid", 7);
        assertEquals("it was reset", ControllerButtonMap.UNMAPPED, play(game).buttons.map(A));

        remap(game, PAD, ControllerMapLayers.button(A), X);
        AppStreamSettings.adoptIdOnly(app, "pc-1", "game-uuid", 7);
        assertEquals("it has its own", X, play(game).buttons.map(A));
    }

    @Test
    public void removingAPcForgetsItsRemapsAndItsGames() {
        ControllerMapLayers.Scope other = ControllerMapLayers.Scope.pc("pc-10");
        remap(pc, PAD, ControllerMapLayers.button(A), B);
        remap(game, PAD, ControllerMapLayers.button(A), X);
        remap(other, PAD, ControllerMapLayers.button(A), Y);
        ControllerMapLayers.forget(app, "pc-1");
        assertEquals(Collections.singleton("pc-10"), ControllerMapLayers.prefs(app).getAll().keySet());
    }

    @Test
    public void aRemapOfAnyGameCountsForAControllerOurXboxDriverWouldTake() {
        assertTrue(ControllerMapLayers.allWorkOverUsbReports(app, OTHER));
        remap(game, OTHER, ControllerMapLayers.button(A), B);
        assertTrue(ControllerMapLayers.allWorkOverUsbReports(app, OTHER));
        remap(game, PAD, ControllerMapLayers.button(PADDLE), B);
        assertTrue("another model's", ControllerMapLayers.allWorkOverUsbReports(app, OTHER));
        remap(game, OTHER, ControllerMapLayers.button(PADDLE), B);
        assertFalse(ControllerMapLayers.allWorkOverUsbReports(app, OTHER));
    }
}
