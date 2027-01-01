# Play together

[Rubylight docs](README.md) › [Play together](README.md#play-together) · [Guests from other devices](multiclient.md) · [Guests in the browser](browser-guests.md) · [Co-op and background streaming](nucleus-coop.md)

Rubylight lets you invite a friend to join your game or share the PC in several ways. They differ in who sees what and what each person needs.

## Pick the way that fits

| You want | Use | Everyone sees | They need |
| --- | --- | --- | --- |
| A friend joins the game you are playing, on their own device | [Guests from other devices](#guests-from-other-devices) | The same picture | A paired device with Nightjar or Moonlight |
| A friend far away plays along with Nightjar, with no PIN and no port forwarding | [Invite a friend over the internet](#invite-a-friend-over-the-internet) | The same picture | Nightjar and your link |
| A friend watches or plays along without installing anything | [Guests in the browser](#guests-in-the-browser) | The same picture | A browser and your link |
| Each player has their own picture in a split-screen game | [Co-op with Nucleus Co-op](#split-screen-co-op) | Their own instance of the game | A paired device each, and a Nucleus Co-op handler for the game |
| You play different games on one TV from one Windows PC | [Two games on one TV](#two-games-on-one-tv) | One shared display with both games | Two compatible windowed games, each set to its own controls |
| You invite a friend over, and each plays their own game on one screen | [Split screen with two PCs](#split-screen-with-two-pcs) | Both games, half the screen each | Two paired PCs, a controller each, and Nightjar on a computer, Android TV or a compatible Android phone or tablet |
| You play a supported game while someone else uses the PC | [Background streaming](#background-streaming) | You see the game and they see the desktop | A controller, a paired device, and the second desktop set up for it or the co-op helper chosen |
| You move your game to another of your devices, or add a second screen | [Your own devices](#your-own-devices) | Your game | Your paired devices |

## Guests from other devices

A second paired device that joins the running game becomes a **guest** of the device playing: it sees the same picture, hears the same sound and gets a controller of its own as the next player. The keyboard and mouse stay with the player unless they hand them over.

1. Under **Settings → Games → Play together**, set **When another device joins the running game** to **Ask the player** (or **Let in without asking**). It is off by default, so your own devices move between each other without anyone answering.
2. The friend selects the running game in Nightjar and presses **Join**, or starts the running app in Moonlight.
3. You let them in from Nightjar or the console's **Home**, and can change what they may do, kick or block them at any time.

Each guest gets an encoder of its own, so every guest adds load on the GPU. Up to four guests can join, and if the session owner switches monitors live (`Ctrl+Alt+Shift+F1`–`F12`), joined guests follow automatically. [Guests from other devices](multiclient.md) has the details.

## Invite a friend over the internet

**Guest access → Invite a friend** on the console's **Home**, or the **Guests** page of Nightjar's Control Center, makes a link such as `rubylight://invite#...` for one person. Their Nightjar opens it, or takes it pasted under **Add PC**, pairs as a guest without a PIN and finds your PC over the internet; you are asked before they join the game. The link works once and ends after a day by default, and the friend's device gets guest rights only and is unpaired when the invite ends. [Invite a friend over the internet](multiclient.md#invite-a-friend-over-the-internet) has what it needs and what it gives.

## Guests in the browser

While you play in the console's **Stream in the browser** page, an invite link lets up to four friends watch in their browsers, view only or with a controller, or with keyboard and mouse if you allow it. They need no app, account or pairing, and connect straight to your PC with no relay in between. Tight 2-frame per-guest send queues keep a slow viewer from delaying your stream, 12-second handover grace with trickle ICE rides out brief Wi-Fi drops, late-joining guests get the current client-side cursor immediately, and **Kick** and **Revoke** end a guest's or a link's access.

It needs the WebRTC server on. For friends on the internet, pick **Guests are → On the internet** in the **Invite** dialog: Rubylight asks your router to forward the guest ports, puts your public address in the link and shows what the router did, so there is nothing to type. The friend's browser shows a certificate warning to accept once. [Guests in the browser](browser-guests.md) has the setup and what must be reachable.

## Split-screen co-op

For games that [Nucleus Co-op](https://github.com/SplitScreen-Me/splitscreenme-nucleus) supports, Rubylight runs one instance of the game for each player and streams each instance's picture, sound and controller to its own device, up to four players. You download Nucleus Co-op yourself; Rubylight shows the game with a **(Co-op)** entry once it has a handler, and **Home** shows who plays in which slot. A player who steps away keeps their slot for two minutes.

Every instance runs the whole game, so co-op needs a PC that can run the game several times at once. [Co-op and background streaming](nucleus-coop.md) has the setup and the limits.

## Two games on one TV

One Windows PC can send both games to the TV in **one stream**. Before setting up the pair, try both games together on the PC. Choose resizable windowed mode in each, then click one window and check that the other keeps playing and responds only to its own controller. Repeat with the other window active. If either pauses or both respond to the same controller, check the games’ input and background play settings. Windows shares the controllers and gives the keyboard and mouse to the active window.

1. Open **Games → Add games → Two games on one TV** in Rubylight. Name the pair and choose **Side by side** or **Top and bottom**.
2. Pick the two games’ local `.exe` files and save. Choose games that open their own windows directly, without a launcher, extra arguments or administrator rights.
3. Connect both controllers to the device running Nightjar. Set **Controllers** to **Separate players**, open the PC’s game library and start the pair by name. Assign a different controller in each game.

If an XInput game loses its controller when you switch windows, try **Virtual controller type → Xbox 360 (works without focus)** on the pair. Every open XInput game can read those controllers. Each game still needs to accept only its own player’s input.

The TV sees the **whole streamed display**, including other windows and notifications. Use **System** or **Game only** for shared audio. **Display app** can pick just the game in front. Turn off background streaming for that device. Closing one game leaves the other running in its half. **Quit game** ends both, so save both games first. To change the layout, edit the pair in Games and start it again. If the games no longer fill their halves after you reconnect, save, quit the pair and start it again.

## Split screen with two PCs

Invite a friend over and share one screen: on a computer, Android TV or a compatible Android phone or tablet, Nightjar shows a stream from each of two PCs on the same screen, side by side or one above the other. Each half has its own game, controllers and sound output. This is not split-screen co-op, where one PC runs a game several times and each player has a screen of their own.

1. Pair both PCs with the device at the screen. **Split screen** then stands beside the PC selector on Nightjar's Home.
2. Pick a PC and a game for each side, and the layout. The sides share one bitrate, half each unless you move the slider.
3. When both play, every controller presses left or right to choose its side. The keyboard and mouse stay together on one side.

A friend can also join during a stream: add the second PC in the Control Center's **Split screen** section. It also moves controllers, shares the bitrate and ends a side; the other side then takes the whole screen.

Both sides use the device's own microphone until you give one of them another. Something copied on one PC stays off the other.

It works in Nightjar for Windows, Linux and macOS, on Android TV, and on Android phones and tablets that can show two windows side by side (most with Android 12L or later). The apps for LG TVs, Apple TV, iPhone and iPad do not have it. [How split screen works](../client/docs/split-screen.md) has the details.

## Background streaming

A device plays a game while someone else uses the PC. **Settings → Games → Play together → Background game mode** decides how, and Rubylight never switches by itself. With **Second desktop**, the default, turn on [**Games in the background**](workstation-mode.md#faq) in the Second desktop setup: one device plays in a Windows session of its own, with its own sound and one controller. Or [choose **Co-op helper**](nucleus-coop.md#background-streams) and save.

The helper runs one game instance with controller input. The person at the PC keeps the desktop, keyboard and mouse and sees a notification when the game starts. Audio may still play on the PC if no virtual playback device is available. Games with anti-cheat cannot use this mode. See [Background streaming](configuration.md#background-streaming).

## Couch Party Audio

When multiple Nightjar devices share a session, **Couch Party Audio** lets each player tune their own mix without changing what anyone else hears:

- **Game and voice balance.** Adjust game volume and party voice volume independently, and choose voice ducking (**Off**, **Subtle −6 dB** or **Clear −12 dB**) so game sound dips when someone speaks.
- **Per-guest mix.** Mute, scale or stereo-pan each guest individually; your own microphone is always excluded from your mix so you never hear echo. Solo streams at default settings bypass the mixer completely with zero added latency or allocations.
- **Sound on the PC too.** The session owner can mirror game audio to the PC's physical speakers or AV receiver live from Nightjar's Party Audio controls, or turn on **Keep PC audio playing** (`play_audio_on_pc`) per game, per device or globally in the console (ignoring global virtual speakers when enabled). A crash-safe recovery journal (`party-audio-recovery.json`) restores Windows' default playback device cleanly when the stream ends or after a crash.

See [Couch Party Audio](native-api.md#couch-party-audio-audioparty) for the control protocol and native API details.

## Your own devices

- **Continue here** (Nightjar) moves the running game's stream to the device in your hand; the game keeps running.
- **Stream here too** (Nightjar) shows the running game on a second device as well.
- **Dual screen** (Nightjar) streams a second display of the PC to the same device.
- In Nightjar, choose **Continue here** on the new device when offered. With any Moonlight client, leave the first stream and start the same game on the other device to resume it.

See [Displays](features.md#displays) and [Control from a client](features.md#control-from-a-client).
