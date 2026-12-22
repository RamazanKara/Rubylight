# Everyday use

[Rubylight docs](README.md) › [Everyday use](README.md#everyday-use) · [Configuration](configuration.md) · [Troubleshooting](troubleshooting.md)

Once you can stream [Desktop](getting-started.md#pair-a-device-and-start-desktop), use this guide to add games, manage devices and check a stream. The [configuration reference](configuration.md) lists each setting, key and default.

## The console

The console is Rubylight's web page on the PC, at **https://localhost:47990**. **Open Rubylight** in the tray icon's menu opens it too. The first six pages are in the sidebar; the rest are under **Advanced** below them. On a phone, **Home**, **Games**, **Devices** and **Settings** are tabs at the bottom, and **Menu** beside them holds everything else.

| Page | What it is for |
| --- | --- |
| **Home** | See what is running, the active device and stream health, with **Stream details** for graphs and timing. Warnings, paused games, co-op seats and guest requests show here. |
| **Games** | Add games from launchers or folders, manage covers and set options for individual games. |
| **Workstations** | Set up [Workstation Mode](workstation-mode.md), a second Windows desktop for work, and choose which devices may use it. |
| **Devices** | **Pair a device**, and choose what each one may do and its own stream settings. |
| **Settings** | Opens on **Essentials**, the few settings most people change. The tabs beside it hold all the others, and **Search settings** finds any of them, ready to change in the results. |
| **Help** | The PC's address for a device that doesn't find it, **Log analysis**, the **Graphics card check** and the **Support bundle**. |
| **Advanced → Troubleshoot** | Restart or quit Rubylight, arrange the displays and bring back the saved layout, check the Windows session, the USB/IP driver and the co-op helper, and find crash reports and **Settings backup**. |
| **Advanced → Sessions** | What streams now and the streams that ended, with why each ended. |
| **Advanced → Clips** | Instant replays and recordings saved on this PC, with the live replay and recording controls while a device streams ([Stream DVR and clips](configuration.md#stream-dvr-and-clips)). |
| **Advanced → Logs** | What Rubylight writes down, as it happens. |
| **Advanced → Stream in the browser** | Play a game in this browser tab ([WebRTC server](webrtc.md)). |
| **Advanced → API tokens**, **Webhooks** | Let a script use Rubylight ([API](api.md)), or tell another service what happens on the PC ([Webhooks](webhooks.md)). |

The button with the PC's name at the foot of the sidebar (on a phone, the end of **Menu**) shows the PC's address and Rubylight's version, switches between the light and dark theme, and has **Sign out**. **Ctrl+K** (⌘K on a Mac) finds any page, game, device, setting or action, such as **Pair a device**, **Sync games now** or **Restart Rubylight**, from anywhere in the console; **Search** in the sidebar opens the same. A setting takes effect when you select **Save changes**; a stream that is already running keeps its settings until it starts again, and a few settings say **Applies after a restart** ([Save, reconnect and restart](configuration.md#save-reconnect-and-restart)).

### Check a live stream

1. On **Home**, check the game and connected device. The row below them shows the stream's health and recent readings. If it says **Waiting for PC**, wait for the next update.
2. Select that row to open **Stream details**. Compare frame rate, bitrate and host frame time over the last two minutes. The timing breakdown shows where the PC spent time capturing, converting, encoding and sending frames.
3. Choose **Copy diagnostics** there while the problem is happening, and paste it into your report. After the stream ends, **Advanced → Sessions** shows how it ran and **How it ended**. For ongoing issues, open **Help**: **Log analysis** explains known failures, and **Download support bundle** makes the file for a bug report.

### Stream tips

When a device keeps losing pictures at its bitrate, **Home** shows one card after a stream: "Pictures were lost in 4 of the last 5 streams at 80 Mbps to Living room TV." It never appears while a device streams, and nothing changes unless you choose it.

- **Try 55 Mbps** sets that bitrate as the limit of this one device (`max_bitrate` in its settings) from its next stream. **OK** puts the card away, **Undo** puts back exactly what the device had before. If you changed the limit yourself in the meantime, yours stays.
- After four more evenings, Rubylight checks whether it helped. If pictures are still lost, the card offers the way back.
- **No thanks** ends that tip for good. So does leaving it unanswered on three days. **Why?** shows the numbers.

A tip needs lost pictures on four of the last five evenings, in streams of five minutes or more. An evening counts once, however many streams it had. The PC knows only what the device reports as lost, not how fast it decodes. Nightjar 8.0.3 and later gives its own tips, so the card covers Moonlight and other apps. Nightjar does not tell the PC its version, so the card also stays away from slightly older ones.

The measurements and your answers stay on this PC in `stream-tips.json`, without device names. If that file is lost, the tips start over; a limit you accepted stays in the device's settings. **All settings → This PC › Stream tips** (`stream_tips`) turns the tips off and deletes the file.

## Games and apps

Rubylight finds the games your launchers have installed: Steam, Playnite, Epic Games, Battle.net, EA app, Ubisoft Connect, GOG, Xbox and Microsoft Store, and game folders such as `D:\Games`. They appear on **Games** with their covers, and every Moonlight client sees them as apps. At the bottom of the page, **Where your games come from** has a switch for each launcher; its options link leads to the games you want to leave out. **Sync now** there reads the launchers again. A game you remove stays out until you choose **Restore removed games**.

- **Your own apps.** **Games → Add games → Add manually** takes a program, a command with preparation and undo steps, a URL or a document.
- **Covers.** Launchers' own covers are used where they exist. With a SteamGridDB key, Rubylight fetches the rest ([Covers from SteamGridDB](configuration.md#covers-from-steamgriddb)).
- **A game's own settings.** Open a game to give it its own stream, display, input or encoder settings (including **Keep PC audio playing**), a frame limit, a graphics driver profile, or its settings files kept per device ([Settings for one app or device](configuration.md#settings-for-one-app-or-device), [Managed game files](configuration.md#managed-game-files)).
- **Host Hub Sync.** Paired Nightjar devices sync per-game launch profiles, library metadata and ETag-cached cover art directly through the host, with per-device isolation and safe concurrent updates ([Host Hub Sync](native-api.md#host-hub-sync-hubsync)).
- **Playnite.** Games launched through Playnite get the stream's environment and are brought to the front ([Launch focus](configuration.md#launch-focus)).
- **A clean start.** With **Launch curtain** on (**Settings → Games**, off by default), Nightjar keeps the game's cover over the stream while the game starts, instead of the desktop, store windows and splash screens, and the PC brings the game to the front when its store's window covers it. A launcher that wants a sign in or an update, or a Windows administrator prompt, shows on the device with **Show PC screen**; the PC never clicks them. Moonlight and other clients see the start as before ([Launch curtain](configuration.md#launch-curtain)).
- **Who decides a setting.** On a game's page under **Per device** (in **More stream settings**), and in a device's **Settings** under **Stream settings**, each setting is a card that shows which layer decides it (this game on this device, the game, the device, then the host), every layer's value, and **Reset to inherited**.

## Start, leave and end a game

Start a game from the device: pick it in Nightjar or Moonlight. Starting another game while one runs closes the first only after the player confirms.

There are three ways to stop:

| Action | What you get | Use it when |
| --- | --- | --- |
| **Disconnect** | The stream stops; the game keeps running and waits for you to come back. | You will return to the game, from this device or another. |
| **End session** | The stream ends and the PC's displays and driver settings go back; the game keeps running. | You are done streaming but the game should stay open. |
| **Close game** | As End session, and the game quits. | You are done playing. It needs [host control](#devices-and-permissions). |

Nightjar offers all three in its Control Center. Any Moonlight client reaches them through the [couch menu](configuration.md#couch-menu): hold L3+R3, press Ctrl+Alt+Backspace or hold the top-left corner of the screen. Moonlight's own **Quit** closes the game.

**Pause a game for later.** With **Quick Suspend** set to **Allow from devices** (**Settings → Games**, off by default), **Suspend game** on Nightjar's Control Center (**Power**) or on the console's Home pauses the game's own processes, and **Resume game** picks it up later, from the same device or another. A paused game keeps its session for up to two hours after its device leaves. Rubylight refuses, with the reason, a game while anti-cheat runs on the PC, and co-op and guest sessions; if Rubylight stops or crashes while a game is paused, the game is resumed. Leave it off for online games ([Quick Suspend](configuration.md#quick-suspend)).

**Keep a moment.** With **Instant replay & clips** on (**Settings → Picture → Stream DVR and clips**, off by default), the PC keeps the last 30 to 120 seconds of the stream in memory: **Clips** in Nightjar's Control Center or the console's **Clips** page saves them as an MP4 clip, or starts and stops a recording, without encoding again. While it is on, the encoder adds a keyframe every 4 seconds; PyroWave streams and passthrough sound can't be clipped ([Stream DVR and clips](configuration.md#stream-dvr-and-clips)).

**Switch monitors or mirror PC sound mid-stream.** During a desktop or game stream (with keyboard permission, outside the couch menu, background sessions and single-window capture), press `Ctrl+Alt+Shift+F1`–`F12` to switch capture across active monitors without disconnecting. To keep sound playing on your PC's speakers or AV receiver alongside a stream, turn on **Keep PC audio playing** (`play_audio_on_pc`) globally, per device or per game, or toggle host speaker mirroring live from Nightjar's [Couch Party Audio](play-together.md#couch-party-audio) controls; Windows' default speaker is restored cleanly on exit or after a crash.

**Close app on disconnect** (**Settings → Games**, off by default) closes a game once no device is left in it. Leave it off if you ever come back to a game you left; with it on, leaving the stream closes the game. Each game can follow this default or choose for itself ([Close apps on disconnect](configuration.md#close-apps-on-disconnect)).

## Devices and permissions

Select **Pair a device** on **Devices**, on Home or in the tray menu, then scan the QR code with Nightjar or enter the PIN the device shows ([Pair a device](getting-started.md#pair-a-device-and-start-desktop)). **Pairing access** there says what the new device may do:

- **Play games** (the default): games, co-op and every kind of input.
- **Watch only**: see the games and watch a running stream, without launching anything.
- **Everything**: also the clipboard and host commands. The first device you pair gets it.

To change it later, select **Settings** beside the device on **Devices**, choose under **This device can**, and select **Save**.

Some permissions are never part of pairing. They are in the same place, under **Custom permissions**: **Host control** (quit games, change graphics driver settings, install a Rubylight update and manage guests), **Sleep PC**, **Restart and shut down PC**, file transfer and USB devices; folders you share have their own section, **Shared folders**. Grant them to devices you hold yourself ([Host control for a device](configuration.md#host-control-for-a-device)).

Each device can also have its own stream preset, display layout, controller type and encoder overrides, and commands that run when it connects and leaves ([Settings for one app or device](configuration.md#settings-for-one-app-or-device), [Device connect and disconnect commands](configuration.md#device-connect-and-disconnect-commands)). Once your devices are paired, you can turn **Allow pairing** off (**Settings**, on **Essentials**) so no new device can pair.

## Workstations

On Windows Pro, Education, and Enterprise, **Workstation Mode** streams approved desktop apps inside an isolated background Windows child session over dedicated mutual TLS 1.3 while someone else uses or plays at the PC. See the [Workstation Mode guide](workstation-mode.md) for prerequisites and full details. Until you turn it on under **Workstations** and its checks pass, Work streaming stays off and the ordinary **Desktop** stream shares the current Windows session.

Pairing a device gives it no Work permissions. This also applies to the first device, **Everything**, and **Host control**.

1. Open **Workstations** and select **Set up**. **PC checks** lists what this PC still needs; where Rubylight can fix it, the check has a button that shows the exact change first. **Check again** reads the checks again.
2. Under **Approved applications**, add the programs that may start in the workstation. **Shared folders** are optional, and **Port, sound and view** can stay as it is (port `55421`).
3. Select **Enable & verify Workstation Mode**. It starts immediately, without restarting the Rubylight service.
4. Under **Device access**, select **Edit access** for a paired device. Work uses your signed-in Windows account inside the child session. Choose only the permissions you trust that device to use (viewing, control, terminal, clipboard, files, audio playback, internet access, and approval at this PC).
5. Check the changes, select **Save access** and confirm if asked. To remove access for one device, choose **Clear all rights** and then **Save access**. **Revoke all access** removes Work permissions for all devices and cuts off active sessions immediately.

**Resource preference** (**Balanced**, **Protect local gaming**, **Workstation priority**, or **Custom**) governs how Workstation shares CPU and GPU headroom with local gaming. For a controller-only game while someone uses the PC, see [background games with the co-op helper](nucleus-coop.md#background-streams).

## Sleep and wake

- **Wake the PC from a device.** **Wake this PC from a device** on **Settings → Essentials** shows whether devices can wake the PC, and **Turn on** makes the network adapter ready for it. **Wake details** opens **Settings → This PC → Sleep and wake** with each adapter's wake settings. Nightjar and Moonlight wake it with Wake-on-LAN, which works on your home network; from outside it needs a device at home that sends the wake, such as an always-on computer running Nightjar with **Remote wake relay** on (or `nightjar wake-relay`) for Nightjar on desktop or Android ([Wake the PC from away](play-anywhere.md#wake-the-pc-from-away)).
- **Sleep from a device.** A device with **Sleep PC** puts the PC to sleep while nothing streams. It needs a PC with S1, S2 or S3 sleep; on a PC with only Modern Standby the console says why it is missing ([Sleep PC and sleep after idle](configuration.md#sleep-pc-and-sleep-after-idle)).
- **Sleep after idle** (off by default) puts the PC to sleep after the minutes you choose without a stream or local use.
- **Lock PC after streaming** (off by default) locks the PC ten seconds after the last device leaves, so nobody finds it signed in; the next stream shows the lock screen and you sign in from the device ([Lock PC after streaming](configuration.md#lock-pc-after-streaming)).

## Sharing with a device

Each needs a permission you give the device on **Devices** (**Settings** beside the device), and those marked off by default also a switch in **Settings**:

- **Clipboard**: text and images copied on either side reach the other.
- **File transfer** (off by default): send files to the PC and fetch them back ([File transfer](configuration.md#file-transfer)).
- **Shared folders**: browse and download from folders you share, and upload with a write grant ([Shared folders](configuration.md#shared-folders)).
- **USB devices** (off by default): a USB device plugged into the device appears on the PC during a stream ([USB forwarding](usb-forwarding.md)).

[Privacy](privacy.md#your-own-devices) says what each permission lets a device read or change.

## Updates and backups

Rubylight checks for a new release once an hour; the console and the tray menu then name the new version, and it installs only when you choose. **Settings → This PC → Updates** has **Check now**, **Install when idle** and **Install now**. **Install now** ends the running stream while Rubylight restarts; **Install when idle** waits for a quiet minute. **Automatic updates** is on **Notify only** by default; choose **Install automatically** if you would rather never think about updates and accept an update at a time you are not watching ([Updates](configuration.md#updates)).

**Settings backup** (**Advanced → Troubleshoot**) puts the settings, apps, covers, device settings, game settings files and webhooks in one file, with **Download backup** or the tray's **Back up settings**; the pairing identity and sign-in go in only when you choose. **Restore from file** shows what changes, saves the current settings first and restarts the host ([Settings backup and restore](configuration.md#settings-backup-and-restore)).
