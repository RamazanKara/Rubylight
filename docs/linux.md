# Stream from a Linux PC

[Install Rubylight](linux-install.md) in the graphical session you want to stream. A desktop
stream uses the monitors and sound of that login. For a game that should have its own screen,
sound and controls, see [Gamescope](#gamescope). Both work with Moonlight and Nightjar.

## First start

Open **Rubylight** in the applications menu or run `rubylight-start` as the signed-in user.
Set a password in the console, normally at <https://localhost:47990>, then open **Devices**
and pair the client with its four-digit PIN. Keep the administration console on the host.

On a standalone compositor, run these commands from its startup hook after the display is ready.
Import only the variables the session sets. The service needs the compositor's socket to find
screens and windows.

```sh
systemctl --user import-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
systemctl --user restart rubylight.service
```

Open **Desktop** first. Confirm the right screen, sound and pointer, then disconnect and
reconnect. For discovery and connection problems, see [Troubleshooting](troubleshooting.md#moonlight-cannot-find-or-pair-with-the-pc).

## Choose what the client sees

| Source | How it works |
| --- | --- |
| Wayland desktop | Rubylight uses image copy or screencopy where available, Mutter on GNOME and KWin on Plasma. Plasma 6.6.3 or newer gives the smoothest picture; before, KWin paces pictures by a clock of its own, so a display above 60 Hz may be less even. The screen-sharing portal may ask you to select a screen locally. |
| X11 desktop | A local X server supplies changed pictures through shared memory. Select a RandR output to limit capture to one monitor. |
| App window | Select **App window** in the game's capture settings. Rubylight follows a window belonging to the game. A launcher that exits early may need the executable name of the actual game. |
| Virtual display | Use a compositor's supported virtual output or the [optional display driver](linux-vdisplay-install.md). The driver is unnecessary for ordinary desktop capture and Gamescope. KDE Plasma before 6.6 makes virtual displays at 60 Hz only; for more, install the driver or stream a monitor of the PC. |

A window stream uses a native surface on Sway with foreign-toplevel identifiers and image
copy, a KWin window ID on supported Plasma sessions, or an XComposite pixmap on local X11.
On GNOME Wayland, a system installation can use the [optional GNOME Shell extension](../packaging/linux/gnome/README.md)
to identify windows on the current workspace for Mutter. You enable the extension yourself.
The compositor must expose the identity of the window and its owner. On X11, the server must
support Composite and X-Resource. Other desktops can still stream a screen or a game in Gamescope.

While a window starts, is minimised or is being replaced, the picture stays black. By default
the stream ends if the window closes and stays closed for five seconds. Choose a focus or
close action that shows the desktop only if the client may also see other apps. Pointer
coordinates follow the captured window when it moves. **Privacy curtain** can cover the
other monitors during a stream on X11 and on compositors with layer shell.

## Gamescope

Install Gamescope, libei and XWayland. In the console, enable Gamescope on an app with
a command that stays alive until the game exits. Close any copy of its launcher already
running on the desktop. Launch it from the client. Rubylight gives the game a headless
display at the requested size and rate, and routes its sound and input to that session.
If the game is silent, desktop audio should stay out of the stream.

A Steam game from the library starts there with Steam's desktop client, whose own questions
show in the stream too. For Steam's controller interface add an app with `steam -gamepadui`.
The picture is black until the first window opens. Without the controller interface, a window
that opens later comes to the front, so close a chat or news window of Steam to get back to the
game.

The owner can invite a paired device to the running game, control its input permissions
and revoke access. **Continue Here** moves the game to another device. The guest uses
the existing screen and game audio. Changing the guest's speaker preference leaves
playback on the PC under the owner's control.

