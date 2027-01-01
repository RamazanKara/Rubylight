# Everyday use

[Rubylight docs](README.md) › [Everyday use](README.md#everyday-use) · [Configuration](configuration.md) · [Troubleshooting](troubleshooting.md)

Once you can stream [Desktop](getting-started.md#pair-a-device-and-start-desktop), use this guide to add games, manage devices and check a stream. The [configuration reference](configuration.md) lists each setting, key and default.

## The console

The console is Rubylight's web page on the PC, at **https://localhost:47990**. **Open Rubylight** in the tray icon's menu opens it too. The first six pages are in the sidebar; the rest are under **Advanced** below them. On a phone, **Home**, **Games**, **Devices** and **Settings** are tabs at the bottom, and **Menu** beside them holds everything else.

| Page | What it is for |
| --- | --- |
| **Home** | See what is running, the active device and stream health, with **Stream details** for graphs and timing. Warnings, paused games, co-op seats and guest requests show here. |
| **Games** | Add games from launchers or folders, manage covers and set options for individual games. |
| **Second desktop** | Set up [Second desktop](workstation-mode.md), a second Windows desktop, and choose which devices may use it. |
| **Devices** | Pair a device, choose what it can do and set its stream preferences. |
| **Settings** | Start with **Quick settings** for **Smoothness**, **Picture**, **Sound** and **Controls**. Search once across all settings or open **Expert** for the encoder, capture and codecs. |
| **Help** | The PC's address for a device that doesn't find it, **Log analysis**, the **Graphics card check** and **Report a problem**, with the support bundle. |
| **Advanced → Troubleshoot** | Restart or quit Rubylight, arrange the displays and bring back the saved layout, check the Windows session, the USB/IP driver and the co-op helper, and find crash reports and **Settings backup**. |
| **Advanced → Sessions** | What streams now and the streams that ended, with why each ended. |
| **Advanced → Clips** | Instant replays and recordings saved on this PC, with the live replay and recording controls while a device streams ([Stream DVR and clips](configuration.md#stream-dvr-and-clips)). |
| **Advanced → Logs** | What Rubylight writes down, as it happens. |
| **Advanced → Stream in the browser** | Play a game in this browser tab ([WebRTC server](webrtc.md)). |
| **Advanced → API tokens**, **Webhooks** | Let a script use Rubylight ([API](api.md)), or tell another service what happens on the PC ([Webhooks](webhooks.md)). |

Select the PC’s name at the foot of the sidebar or at the end of **Menu** to see its address and version, switch themes or **Sign out**. **Ctrl+K** (⌘K on a Mac) opens console search from any page. **Games** and **Settings** each have one search box for that page.

Choose **Save changes** after editing settings. A stream already running keeps its settings until it starts again. A few settings say **Applies after a restart** ([Save, reconnect and restart](configuration.md#save-reconnect-and-restart)).

### Sign in on this PC

On the PC running Rubylight, keep the suggested username `admin` or change it, then choose a password and select **Create account**. If you imported settings, use the previous console sign-in.

[Recover access on the Windows PC](getting-started.md#open-the-console) with **Reset Rubylight password** and approve the User Account Control (UAC) prompt. Recovery signs out all browsers and revokes API tokens. Devices stay paired. Replace any tokens your scripts need under **Advanced → API tokens**.

### Check a live stream

1. On **Home**, check the game and connected device. **Network round trip** measures how long a message takes to reach the device and return. Capture, encoding, decoding and display add time of their own. **Network jitter** shows how much the timing varies. If it says **Waiting for PC**, wait for the next update.
2. Select the stream health row to open **Stream details**. Compare frame rate, bitrate and host frame time over the last two minutes. The timing breakdown shows where the PC spent time capturing, converting, encoding and sending frames.
3. Choose **Copy diagnostics** there while the problem is happening, and paste it into your report. After the stream ends, **Advanced → Sessions** shows how it ran and **How it ended**. For ongoing issues, open **Help**. **Log analysis** explains known failures, **Download support bundle** makes the file for a bug report, and **Open a report** opens the form for it.

### Stream tips

Nightjar can use recent connection measurements to choose a starting bitrate on **Auto**. If the picture stutters, Nightjar can adjust the stream, explain the change and offer **Undo**. To set a rate yourself, use **Bitrate** in the Control Center. With **Auto-reconnect** on, Nightjar can retry the same game with simpler playback after a decoder failure and explain what changed.

If Moonlight or another client keeps losing frames, opening **Home** after a stream can lower that device’s bitrate on **Auto**. The card explains the change and offers **Undo**. A lower bitrate can smooth playback at the cost of fine detail. If you set a fixed bitrate or limit, Home asks before changing it.

- **Try 55 Mbps** sets that bitrate as the limit of this one device (`max_bitrate` in its settings) from its next stream. **OK** puts the card away, **Undo** puts back exactly what the device had before. If you changed the limit yourself in the meantime, yours stays.
- After four more evenings, Rubylight checks whether it helped. If pictures are still lost, the card offers the way back.
- **No thanks** ends that tip for good. So does leaving it unanswered on three days. **Why?** shows the numbers.

A tip needs lost pictures on four of the last five evenings, in streams of five minutes or more. An evening counts once, however many streams it had. The PC knows only what the device reports as lost, not how fast it decodes. Nightjar 8.1 and later gives its own tips, so the card covers Moonlight and other apps. Nightjar does not tell the PC its version, so the card also stays away from slightly older ones.

The measurements and your answers stay on this PC in `stream-tips.json`, without device names. If that file is lost, the tips start over; a limit you accepted stays in the device's settings. **Settings → This PC → Stream tips** (`stream_tips`) turns the tips off and deletes the file.

## Games and apps

Rubylight finds the games your launchers have installed: Steam, Playnite, Epic Games, Battle.net, EA app, Ubisoft Connect, GOG, Xbox and Microsoft Store, and game folders such as `D:\Games`. They appear on **Games** with their covers, and every Moonlight client sees them as apps. At the bottom of the page, **Where your games come from** has a switch for each launcher; its options link leads to the games you want to leave out. **Sync now** there reads the launchers again. A game you remove stays out until you choose **Restore removed games**.

- **Your own apps.** **Games → Add games → Choose a program** takes a program, a command with preparation and undo steps, a URL or a document.
- **Covers.** Launchers' own covers are used where they exist. With a SteamGridDB key, Rubylight fetches the rest, and **Find cover** on a game's page lets you choose from many ([Covers from SteamGridDB](configuration.md#covers-from-steamgriddb)).
- **The game page.** Open a game to see its cover, playtime and clips when available. Choose **Stream settings** to customize how it streams. **Custom for this game** keeps your changes with that game. **Use default** removes an individual choice ([Settings for one app or device](configuration.md#settings-for-one-app-or-device), [Managed game files](configuration.md#managed-game-files)).
- **Game info.** Nightjar shows the details your PC shares, including artwork, store and playtime when available. This works without an API key. On desktop, **Get game info from Steam** is available for games with a known Steam ID. Selecting it sends that numeric ID directly to Steam. There is no Rubylight proxy. [Privacy](privacy.md) describes the optional online services.
- **Playnite.** Games launched through Playnite get the stream's environment and are brought to the front ([Launch focus](configuration.md#launch-focus)).
- **A clean start.** With **Launch curtain** on (**Settings → Games**, off by default), Nightjar keeps the game's cover over the stream while the game starts, instead of the desktop, store windows and splash screens, and the PC brings the game to the front when its store's window covers it. A launcher that wants a sign in or an update, or a Windows administrator prompt, shows on the device with **Show PC screen**; the PC never clicks them. Moonlight and other clients see the start as before ([Launch curtain](configuration.md#launch-curtain)).
- **Which setting applies.** If the same setting is saved in several places, Rubylight checks this game on this device first, then the game, then the device, then the PC. The setting shows where its value comes from.

## Start, leave and end a game

Choose a game in Nightjar or Moonlight. If it’s running on a different device, Nightjar’s Home can show **Playing on Phone · Continue here**. Choose **Continue here** and confirm the move. This transfers the stream from the other device. The PC checks your permissions first.

In Nightjar, open the **Control Center** for common actions. **More** opens the other controls. The wheel offers shortcuts into the same menu. For Moonlight, open the [Couch menu](configuration.md#couch-menu) by holding **L3+R3**, pressing **Ctrl+Alt+Backspace** or holding the top-left corner of the screen.

| Action | What happens |
| --- | --- |
| **Leave** | Your stream stops. The game normally keeps running on the PC so you can return. **More → Power → Leave and restore PC** also gives the PC its screen and sound back on supported hosts. |
| **Pause** | The PC pauses the game’s processes. Choose **Resume game** to carry on. |
| **Quit game** | Closes the game on the PC. Save first. Your device needs [Host control](#devices-and-permissions) and **Launch apps**, and only the device that started the game or took it over can quit it. |

**Switch apps on Android.** During a single-screen game you can switch apps for up to two minutes without picture-in-picture. Video still uses data. Audio, microphone, input and clipboard sync pause. Return from Recents or tap the stream notification. Locking the screen, using the app PIN, a second display or USB forwarding can end the connection sooner.

**Pause for later.** Select **Settings → Games → App behavior → Pause games → Allow from devices** to offer **Pause** on Home and in Nightjar under **More → Power**. Pausing is off by default. A paused game normally waits up to two hours after you leave. Anti-cheat, co-op and guest sessions can prevent pausing. Keep it off for online games.

**Play something else.** If you left a game running and the PC can keep both games open, choose **Pause and play** when starting the next one. This keeps the first game in memory. Quit the second game to return to the paused one, then choose **Resume game**. If you choose **Quit game** instead, the first game closes ([Pause games](configuration.md#pause-games)).

**Save and share a clip.** Turn on **Instant replay & clips** in **Settings → Picture → Stream DVR and clips**. Use **More → Clips → Save clip** in Nightjar or open **Advanced → Clips** in the console. After you play, Nightjar shows new clips with **Share**. You can also find clips on the game page. The PC records only when you enable this feature ([Stream DVR and clips](configuration.md#stream-dvr-and-clips)).

**Switch monitors or mirror PC sound mid-stream.** During a desktop or game stream (with keyboard permission, outside the Couch menu, background sessions and single-window capture), press `Ctrl+Alt+Shift+F1`–`F12` to switch capture across active monitors without disconnecting. To keep sound playing on your PC's speakers or AV receiver alongside a stream, turn on **Keep PC audio playing** (`play_audio_on_pc`) globally, per device or per game, or toggle host speaker mirroring live from Nightjar's [Couch Party Audio](play-together.md#couch-party-audio) controls; Windows' default speaker is restored cleanly on exit or after a crash.

**Quit game when everyone leaves** (**Settings → Games**, off by default) closes a game once no device is left in it. Leave it off if you ever come back to a game you left; with it on, leaving the stream closes the game. Each game can follow this default or choose for itself ([Quit game when everyone leaves](configuration.md#quit-game-when-everyone-leaves)).

## Devices and permissions

On the PC, choose **Pair a device** on **Devices**, on **Home** or in the tray menu. On your home network, scan the QR code with Nightjar. If you start pairing from a device instead, its request replaces the QR code. Check the name and enter the four-digit PIN shown on that device. **Use PIN** lets you switch methods before a request arrives ([Pair a device](getting-started.md#pair-a-device-and-start-desktop)).

Open **Pairing access** to choose what the next device may do.

- **Play games** (the default): games, co-op and every kind of input.
- **Watch only**: see the games and watch a running stream, without launching anything.
- **Everything**: also the clipboard and host commands. The first device you pair gets it.

To change it later, select **Settings** beside the device on **Devices**, choose under **This device can**, and select **Save**.

Some permissions are never part of pairing. They are in the same place, under **Custom permissions**: **Host control** (quit games, change graphics driver settings, install a Rubylight update and manage guests), **Sleep PC**, **Restart and shut down PC**, file transfer and USB devices; folders you share have their own section, **Shared folders**. Grant them to devices you hold yourself ([Host control for a device](configuration.md#host-control-for-a-device)).

Each device can also have its own stream preset, display layout, controller type and encoder settings, and commands that run when it connects and leaves ([Settings for one app or device](configuration.md#settings-for-one-app-or-device), [Device connect and disconnect commands](configuration.md#device-connect-and-disconnect-commands)). Once your devices are paired, you can turn **Allow pairing** off (**Settings → Network → Pairing**) so no new device can pair.

<a id="workstations"></a>

<a id="work"></a>

## Second desktop

On Windows Pro, Education and Enterprise, [Second desktop](workstation-mode.md) opens a private desktop for approved programs while someone else uses the PC. The ordinary **Desktop** stream shares the current Windows session. Pairing alone gives no access to the second desktop, even for the first device or one with **Everything** or **Host control**.

1. Open **Second desktop → Set up**. Run **PC checks** and review any fix before applying it.
2. Add **Approved applications**. Choose any **Shared folders**, then review **Picture and sound**.
3. Select **Enable & verify second desktop**. The page updates as checks finish and devices connect.
4. Under **Device access**, select **Edit access**. Choose **View**, **Control** or **Full access**, or use **Custom** for individual permissions. Internet access always needs a separate choice in **Custom**.
5. Check the changes, select **Save access** and confirm if asked. To remove access for one device, choose **Clear all rights** and then **Save access**. **Revoke all access** removes second desktop permissions for all devices and ends active connections immediately.

Second desktop uses your signed-in Windows account. Grant access only to trusted devices. **Resource preference** lets you balance the second desktop with local gaming. To play a game with a controller while someone uses the PC, see [background streaming](configuration.md#background-streaming).

## Sleep and wake

- **Wake the PC from a device.** **Wake this PC from a device** on **Settings → Quick settings** shows whether devices can wake the PC, and **Turn on** makes the network adapter ready for it. **Wake details** opens **Settings → This PC → Sleep and wake** with each adapter's wake settings. Nightjar and Moonlight wake it with Wake-on-LAN, which works on your home network; from outside it needs a device at home that sends the wake, such as an always-on computer running Nightjar with **Remote wake relay** on (or `nightjar wake-relay`) for Nightjar on desktop or Android ([Wake the PC from away](play-anywhere.md#wake-the-pc-from-away)).
- **Sleep from a device.** A device with **Sleep PC** puts the PC to sleep while nothing streams. It needs a PC with S1, S2 or S3 sleep; on a PC with only Modern Standby the console says why it is missing ([Sleep PC and sleep after idle](configuration.md#sleep-pc-and-sleep-after-idle)).
- **Sleep after idle** (off by default) puts the PC to sleep after the minutes you choose without a stream or local use.
- **Lock PC after streaming** (off by default) locks the PC ten seconds after the last device leaves, so nobody finds it signed in; the next stream shows the lock screen and you sign in from the device ([Lock PC after streaming](configuration.md#lock-pc-after-streaming)).

## Sharing with a device

The clipboard, files and folders need a permission you give the device on **Devices** (**Settings** beside the device), and file transfer also a switch in **Settings**:

- **Clipboard**: text and images copied on either side reach the other.
- **File transfer** (off by default): send files to the PC and fetch them back ([File transfer](configuration.md#file-transfer)).
- **Shared folders**: browse and download from folders you share, and upload with a write grant ([Shared folders](configuration.md#shared-folders)).
- **USB devices** (off until you press **Set up** once under **Devices**): a wheel, a joystick or a drive plugged into the device works on the PC during a stream. Your own devices with **Keyboard** and **Mouse** may use it then ([USB devices](usb-forwarding.md)).

[Privacy](privacy.md#your-own-devices) says what each permission lets a device read or change.

## Updates and backups

Rubylight checks for a new release once a day; the console and the tray menu then name the new version, and it installs only when you choose. **Settings → This PC → Updates** has **Check now**, **Install when idle** and **Install now**. **Install now** ends the running stream while Rubylight restarts; **Install when idle** waits for a quiet minute. **Automatic updates** is on **Notify only** by default; choose **Install automatically** if you would rather never think about updates and accept an update at a time you are not watching ([Updates](configuration.md#updates)).

**Settings backup** (**Advanced → Troubleshoot**) puts the settings, apps, covers, device settings, game settings files and webhooks in one file, with **Download backup** or the tray's **Back up settings**; the pairing identity and sign-in go in only when you choose. **Restore from file** shows what changes, saves the current settings first and restarts the host ([Settings backup and restore](configuration.md#settings-backup-and-restore)).
