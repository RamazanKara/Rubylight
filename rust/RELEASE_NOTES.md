# Rubylight 8.3.1 for Windows, Linux and Mac

[Documentation](../docs/README.md) · [Install and migrate](../docs/getting-started.md) · [Configuration](../docs/configuration.md) · [Features](../docs/features.md)

**Release history:** [8.3.1](#new-in-831) · [8.3.0](#new-in-830) · [8.2.1](#new-in-821) · [8.2.0](#new-in-820) · [8.1.7](#new-in-817) · [8.1.6](#new-in-816) · [8.1.5](#new-in-815) · [8.1.4](#new-in-814) · [8.1.3](#new-in-813) · [8.1.2](#new-in-812) · [8.1.1](#new-in-811) · [8.1.0](#new-in-810) · [8.0.2](#new-in-802) · [8.0.1](#new-in-801) · [8.0.0](#new-in-800) · [7.9.6](#new-in-796) · [7.9.5](#new-in-795) · [7.9.4](#new-in-794) · [7.9.3](#new-in-793) · [7.9.2](#new-in-792) · [7.9.1](#new-in-791) · [7.9.0](#new-in-790) · [7.8.10](#new-in-7810) · [7.8.9](#new-in-789) · [7.8.8](#new-in-788) · [7.8.7](#new-in-787) · [7.8.6](#new-in-786) · [7.8.5](#new-in-785) · [7.8.4](#new-in-784) · [7.8.3](#new-in-783) · [7.8.2](#new-in-782) · [7.8.1](#new-in-781) · [7.8.0](#new-in-780) · [7.7.1](#new-in-771) · [7.7.0](#new-in-770) · [7.6.0](#new-in-760) · [7.5.1](#new-in-751) · [7.5.0](#new-in-750) · [7.4.2](#new-in-742) · [7.4.1](#new-in-741) · [7.4.0](#new-in-740) · [7.3.2](#new-in-732) · [7.3.1](#new-in-731) · [7.3.0](#new-in-730) · [7.2.0](#new-in-720) · [7.1.2](#new-in-712) · [7.1.1](#new-in-711) · [7.1.0](#new-in-710) · [7.0.4](#new-in-704) · [7.0.3](#new-in-703) · [7.0.2](#new-in-702) · [7.0.1](#new-in-701) · [7.0.0](#new-in-700) · [older versions](RELEASE_NOTES_OLD.md)

Rubylight, called Butterpollo until rc.29, is written in Rust: host, native helpers, service and setup, with a Svelte web console. The 8.3.1 installer is named `rubylight-setup-8.3.1.exe` and upgrades an existing Vibepollo or Butterpollo installation in place, keeping settings, paired devices, the app library and covers. Codec SDKs and Windows drivers remain external components; the setup installs the drivers.

## New in 8.3.1

**Your first game in minutes, fullscreen games without the stutter, and monitors that come back just as you left them.** Rubylight 8.3.1 has a small number and a lot inside: about 80 improvements and fixes, many of them because you told us what went wrong.

- **Playing in minutes.** Install with one click, scan one code with your phone, and let your devices through Windows Firewall with one button.
- **No more stutter from 120 to 60 Hz.** Fullscreen games on Windows now keep the virtual display at its full refresh rate.
- **KDE Plasma at full speed.** In our measurements, a 60 fps game now streams with 60 pictures a second while the mouse moves, instead of about 30.
- **USB from your sofa.** Press **Set up** once, and drives, wheels and drawing tablets plugged in at your device work on the PC. Your wheel is there before the game starts.
- **Everything back in its place.** Your game returns to the stream after a lost connection, and your monitors come back sooner when it ends.
- **No monitor, no dummy plug.** Debian and Ubuntu get virtual displays as an ordinary package, and Rubylight now runs on NixOS.

**Get Nightjar 8.3.1 with it:** some of this needs both. It brings a first start in three steps, **Pair again** with one press, your Steam controller layouts for each game and an app of its own for rooted LG TVs. [See what’s new in Nightjar](https://github.com/RamazanKara/nightjar/releases/tag/v8.3.1).

#### Thank you!

Thanks to **JackRushante** (@JackRushante, [#505](https://github.com/RamazanKara/Rubylight/pull/505)), whose first contribution keeps text steady on a quiet PyroWave desktop, and to **Ricardo Silva** (@rtlsilva, [#510](https://github.com/RamazanKara/Rubylight/pull/510)), whose first contribution brings back the covers of games that came over from Vibepollo or Apollo. Welcome, both of you!

**Your reports made this version better:**

- **Linux:** [@yeyeoke](https://github.com/RamazanKara/Rubylight/issues/485) for six reports in one week, each with the trace or the workaround that led to the cause ([#486](https://github.com/RamazanKara/Rubylight/issues/486), [#506](https://github.com/RamazanKara/Rubylight/issues/506), [#507](https://github.com/RamazanKara/Rubylight/issues/507), [#508](https://github.com/RamazanKara/Rubylight/issues/508), [#509](https://github.com/RamazanKara/Rubylight/issues/509)), [@MaxRozendaal](https://github.com/RamazanKara/Rubylight/issues/484) for the measurements that showed how the pointer disturbs a game on KDE Plasma and why a still scene hitched when it began to move ([#511](https://github.com/RamazanKara/Rubylight/issues/511)), [@Felitendo](https://github.com/RamazanKara/Rubylight/issues/378) for asking for controllers before anyone signs in, and [@mrtnvgr](https://github.com/RamazanKara/Rubylight/issues/481) for asking for NixOS.
- **Windows:** [@Shazb0t](https://github.com/RamazanKara/Rubylight/issues/460) for staying with the frame rate drops until we had them, [@stevenx37](https://github.com/RamazanKara/Rubylight/issues/500) for test after test that showed why games froze, [@razz2234](https://github.com/RamazanKara/Rubylight/issues/465) for the game that didn’t come back and for co-op on a laptop with two graphics cards ([#516](https://github.com/RamazanKara/Rubylight/issues/516)), [@Hetex](https://github.com/RamazanKara/Rubylight/issues/482) for the report about two programs fighting over the displays, [@christantoan](https://github.com/RamazanKara/Rubylight/issues/458) for asking for sizes of your own, [@Niz09090](https://github.com/RamazanKara/Rubylight/issues/454) for trying HEVC again and again, [@MuiPicante](https://github.com/RamazanKara/Rubylight/issues/332) for testing Work again, and [@Loyola-London](https://github.com/RamazanKara/nightjar/issues/535) for controllers on Windows Server.
- **Mac:** [@yangzz05](https://github.com/RamazanKara/Rubylight/issues/495) for the reports about sharp text, scrolling and the menu bar icon, and [@cliwen21](https://github.com/RamazanKara/Rubylight/issues/490) for the one about HDR.
- **Everywhere:** [@Warkratos](https://github.com/RamazanKara/Rubylight/issues/487) for the support file that showed why streams over Tailscale stopped, [@VirtualGIT20](https://github.com/RamazanKara/Rubylight/issues/557) for tracing a home network’s pauses to play over the internet, [@joseluisametller](https://github.com/RamazanKara/nightjar/issues/521) for finding the pulsing light, [@vincentbobi-boop](https://github.com/RamazanKara/nightjar/issues/537) for the black bars after turning a tablet back, and [@kinland](https://github.com/RamazanKara/nightjar/issues/254) and [@Larsh01](https://github.com/RamazanKara/nightjar/issues/533) for the ideas about Steam.

Nightjar 8.3.1 has changes by **NickMagic25**, **JustAnotherPU**, **Jason**, **Randy Kim**, **Kamil Postrożny**, **Cliwen21** and **harleybong**. [Its notes](https://github.com/RamazanKara/nightjar/releases/tag/v8.3.1) say what they made.

#### An easier start

- **Install with one click.** Setup asked three pages of questions before it began. Now the first page has **Install Rubylight**, and all you need to play comes with it. The folder, controllers, USB devices and waking the PC are still yours to choose, under **Change folder…** and **Options…**. An update keeps what you chose before.
- **Your first device in two steps.** Home now says where to get Nightjar and shows a QR code that opens the download on your phone, tablet or handheld. Then you choose **Add PC** and **Scan QR code** in Nightjar on your phone or tablet and scan the PC's own code. TVs, computers and Moonlight pair with a PIN from the same page.
- **Windows Firewall in the way? One click lets your devices through.** Home says so when Rubylight's own firewall rules keep devices from finding your PC, and **Allow Rubylight** puts it right: it turns off the rules that shut Rubylight out, tells you their names, and adds its own again. Rules you made for single ports or devices stay as they are.
- **“Ready to play” as soon as you are.** Home no longer warns about a codec your graphics card was built without, and what Rubylight merely chose for you no longer looks like a fault: it is listed under **Good to know**. Work appears on Home once you have set it up. Until then it is in the menu.
- **Something wrong? A useful report in two clicks.** Under **Help → Report a problem**, one button saves the support bundle and the other opens a report that already names your version, system and graphics card. Say what happened and on which device, drop the file in and send it. Before, the form asked for twelve things.
- **Your covers come along from Vibepollo and Apollo.** Games you brought over showed the default cover, and Home warned about a network path. Now they show their own covers again, also if you moved to Rubylight before this version. Thanks to **Ricardo Silva** (@rtlsilva, [#510](https://github.com/RamazanKara/Rubylight/pull/510)).

#### Smoother games

- **Games no longer freeze for seconds during a stream.** It could happen on the virtual display when a game drew more pictures a second than the stream shows, for example 240 for a stream of 120 ([#500](https://github.com/RamazanKara/Rubylight/issues/500)).
- **Fullscreen games stay smooth on the virtual display.** A game in exclusive fullscreen could set the streamed display from 120 to 60 Hz, and a 60 fps stream then dropped to about 40 pictures a second for a moment, several times a minute. Games now find only the display's own fast refresh rate, at every size. Setup updates the display driver for this. If a game insists on 60 Hz, choose **Off (match stream rate)** for it under **Virtual display refresh rate** (#460).
- **Go on playing on a faster device.** A game you started on your phone at 60 fps and take over on another device at 120 fps now gets the faster virtual display it needs. The display used to stay as it was, and pictures got lost every few seconds. Setup updates the display driver for this.
- **Games on KDE Plasma keep their full frame rate while the mouse moves.** Plasma left out pictures of the game while the pointer moved. In our measurements, a game at 60 fps reached the stream with about 30 pictures a second and now does with 60. One at 40 fps went from about 13 to 40, also with a mouse that reports 1,000 times a second. This works when one graphics card does it all and its driver allows it: see [when it applies](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux.md#a-moving-pointer-on-kde-plasma). On Plasma and GNOME, Rubylight also no longer counts movements of the pointer as new pictures.
- **A shorter hitch when a still scene starts to move, on Linux with AMD.** The first moving picture of an HEVC stream is many times as large as the others and can arrive late. In a player's measurements it's now up to a quarter smaller, and the graphics card encodes each picture in about half the time ([#511](https://github.com/RamazanKara/Rubylight/issues/511)).
- **Steady brightness in Dolby Vision, HDR10+ and HDR Vivid.** A small, very bright light that pulses, such as a warning lamp in a dark scene, no longer makes the whole picture brighter and darker with it. When such a light goes out or leaves the picture, the brightness stays for two seconds and then settles gently. Cuts and flashes are followed as quickly as before.
- **Text stays steady on a quiet PyroWave desktop.** Above 60 fps, still text could shimmer at its coloured edges whenever a caret blinked or a spinner turned. Now it keeps one quality, and small changes such as typed letters reach the screen a little sooner. Thanks to **JackRushante** (@JackRushante, [#505](https://github.com/RamazanKara/Rubylight/pull/505)).
- **Packet pacing has a real Off.** Off now sends every picture as fast as your network ports carry it, over Wi-Fi and with PyroWave too. Until now it still slowed streams down on Wi-Fi. If you had chosen Off, your streams stay as they are and the setting now reads **Slower on Wi-Fi only**. Choose **Off** once more under **Settings → Picture → Bitrate and network** to lift that limit as well.

#### Your game and your monitors come back

- **Away from the PC, the game always comes back to your stream.** After a lost connection, Windows moves a game to the PC's own monitor. When you resumed, Rubylight often left it there. Now the game's windows return to the stream every time, at the size they had, also if the PC was used or locked in the meantime (#465).
- **Your monitors come back as you left them, also the one that was late.** A TV or monitor that was switched off, or slow to wake, when a stream ended kept the stream’s HDR, resolution or scaling until Rubylight started again. Now Rubylight tries again while nobody streams, and puts them back once the monitor is there. HDR and scaling that only the stream used no longer stay on your monitor either. Signing out, shutting down and updates give them a few seconds to finish, and **Sleep PC** says for that moment that a stream is still ending. If Rubylight ever stops in the middle of a stream, your main monitor, positions and refresh rates now come back and stay. Only where Windows has made another monitor the main one by then does Rubylight leave them, as that could be your own choice.
- **Another player’s stream no longer decides how your monitors come back.** When a stream that had your monitors off ends while a separate one goes on, they return with their own resolution, refresh rate, HDR and scaling.
- **A stream starts faster when Windows had switched its display off.** Your other monitors keep their refresh rate while it comes back on, so the first picture is there after about 3 seconds instead of 5.
- **The game’s windows follow you to another device.** With **Continue here**, a game that had moved to your monitor meanwhile now goes to the display of the device you continue on.
- **Your monitors come back faster when a stream ends.** With **Extend (make stream primary)** they return in one step instead of five, in our measurements after about half a second instead of more than four. With **Exclusive** it took 4 seconds instead of 6.5.
- **Your other monitors keep their refresh rate during a stream.** A second monitor could fall from 120 to 60 Hz until the stream ended, when the streamed display became the main one or got another refresh rate.
- **Your PC’s sound is back the moment you sit down at it.** If you disconnect in the middle of a game, your PC stays quiet while nobody is there. As soon as somebody uses its keyboard, mouse or touchscreen, its own speakers play the game again. Until now they stayed silent until the game ended. When your device returns, the sound moves back to it. This works on Windows, and on Linux where Rubylight may read the PC’s keyboard and mouse.
- **RTSS doesn’t stay behind after a stream on Windows.** If Rubylight started RivaTuner Statistics Server (RTSS) to limit a game’s frame rate, it closes it again about a minute after the stream, once your game has ended. An RTSS you had running, or whose window you opened, stays open.
- **Leaving Steam Big Picture brings you back to Nightjar.** Close Big Picture on a PC with Windows or Linux and the stream of the **Steam Big Picture** entry ends by itself, as it does with Playnite. If a game is still running, the stream stays until the game ends, too. Steam itself stays open, and on Linux a Steam you have quit is no longer started again to close Big Picture.
- **The first tap lands on the screen you see.** With a virtual display beside your monitors, the PC’s pointer could still be on one of those monitors when you started, and your first tap clicked there. On Windows and Mac, your first tap or mouse move now brings the pointer to the middle of the streamed display first. A pointer that is already there stays where it is, and so does one that somebody at the PC is using.

#### More ways to play

- **USB devices from your sofa.** Press **Set up** once, under **Devices** in the console or under **USB devices** in Nightjar’s menu for the PC, and your PC with Windows or Linux is ready for drives, wheels, joysticks and drawing tablets plugged in at your device. Android then only asks whether Nightjar may use the device. Windows, Linux and Mac need [one step more](https://github.com/RamazanKara/Rubylight/blob/main/docs/usb-forwarding.md#set-it-up-once) on the device you play on. Your own paired devices with keyboard and mouse can use it right away, without a tick for each. Most PCs need no restart for it, and where DualSense sound already works, there is nothing to install. If something goes wrong, the console says what and offers **Try again**.
- **The wheel is there before the game.** A USB device that comes along from Nightjar is on the PC before the game starts, so games that look for a wheel only once find it.
- **You decide who may.** A yes or no for a device always counts. Guests and browsers get USB only when you tick it for them, together with keyboard and mouse. If USB forwarding was on already, everything stays as it was: devices you had not allowed stay without it.
- **The PC looks at each USB device itself.** It reads what the device really is, takes network adapters only if you allow them, waits with new devices while the PC is locked (your keyboard, mouse or controller keeps working in the stream, so you can sign in), and tells you about each new model.
- **Your Steam controller layouts follow the game.** Rubylight now tells Nightjar which Steam game runs, also when you start another one during the stream. On a Steam Deck or a computer where Steam opened Nightjar, your layout for that game can then replace the one for all of Nightjar. Turn on **Use the game's Steam controller layout** in Nightjar under **Settings → Controller → More Controller settings**. It suits layouts that send gamepad buttons.
- **Turn your tablet as often as you like.** Start a stream with the tablet held upright, turn it to landscape and back again, and the picture fills the screen each time. Until now it had black bars once you turned back. A stream that starts in landscape keeps its wide desktop when you hold the tablet upright, because a new shape can throw a running game out of full screen. If you want it to turn as well, choose **Match device** under **Settings → Picture → Streamed display → Display rotation** on the PC (Windows and Linux).
- **From the desktop straight into a game.** If you left the desktop running, starting a game no longer asks you to confirm, because there is nothing to lose. Rubylight still asks when another device is showing that desktop. While you stream the desktop, Nightjar 8.3.1 shows one clear **Leave** in place of **Quit game**. Thanks to **Jason** (@jtsorlinis, [#512](https://github.com/RamazanKara/Rubylight/pull/512)).
- **Take a break without losing your game.** If you let Rubylight quit the game when everyone leaves, you can now give yourself time to come back. Set **Delay before quitting the game** under **Settings → Games → App behavior**, up to a full day. If you return in time, the game just goes on. Thanks to **ouryuk** (@ouryuk, [#520](https://github.com/RamazanKara/Rubylight/pull/520)).
- **Your own sizes for the virtual display.** Some older games only offer sizes your screen doesn’t have, such as 1280×1024. Add up to 8 sizes of your own under **Settings → Picture → Streamed display**, start a new stream and choose the size in the game. The picture keeps its shape, and mouse, touch and pen land where you see them. A stream offers the sizes that fit into its picture, so games still start in the size of your device. This needs Windows 11 23H2 or later; Setup updates the display driver for it.
- **All your games show again.** The game list limits are gone, so Moonlight and Nightjar list every game in your library again. To hide one, remove it under **Games**, or add it to **Excluded games** in its launcher’s options, behind the gear under **Games → Where your games come from**.
- **Stream over the Tailscale built into Rubylight.** Set it up once under **Settings → Network** in Rubylight, use the ordinary Tailscale app on your phone, and play: picture, sound and controls all get through. Before, the PC answered, but the stream stopped at “Setting up the stream”. Only the PC needs the update.
- **Pair Moonlight over the Tailscale built into Rubylight.** Add the PC by its Tailscale address in any Moonlight app, then type its PIN in the console on the PC, or approve it from a paired Nightjar. Before, the PC refused and asked for its own network.
- **Play over the internet goes easy on your router.** To be found from outside, your PC asks other computers on the internet, and each one takes a place in your router. With four devices Rubylight now asks fewer than 50 a minute instead of nearly 300, and about half as many in the first minute after a start. Small routers, and providers that share one address among several homes, have more room left for everything else at home. If the internet is gone, Rubylight only checks now and then until it's back.
- **Your PC is there again soon after a power cut or sleep.** When the PC was up before the router, or woke before its network did, devices away from home could take five minutes to find it. Now it's usually less than a minute. A connection that drops out for a few seconds no longer gets in the way either.

#### New on Linux

- **Virtual displays on Debian and Ubuntu.** Your Linux PC gets a display in the size and refresh rate of your device, even without a monitor or a dummy plug. The driver for it is now an ordinary package for Debian 13 and Ubuntu 24.04 or newer: download `rubylight-vdisplay-dkms` from the files below. [The guide](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux-vdisplay-install.md) has the commands, also for Secure Boot.
- **Rubylight on NixOS.** Add the flake from the repository and turn on `services.rubylight.enable`. The host starts with your desktop. `beforeSignIn` starts it with the PC on a server without a screen, and `virtualDisplays` builds the virtual display module for your kernel. The [NixOS page](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux-nixos.md) has the lines to copy.
- **Controllers before anyone signs in.** Private Gamescope games that stream right after the PC starts now take controllers too. Turn on **Settings → This PC → Sleep and wake → Stream private games before anyone signs in**. The console then shows what your PC still needs, with the command to copy. Nobody gets access to input devices until an administrator adds them. Do that only on a PC of your own, for a user you trust: their programs can then type into the session of whoever sits at the PC.
- **You see the mouse pointer in private Gamescope games.** Menus reacted to the mouse, but no pointer was in the picture. Now there is one, in every mouse mode, and none while a game hides it. This needs the new Rubylight Gamescope package.
- **Steam Big Picture fills the whole private display from the start.** On some PCs it was drawn small in a corner until its window changed size. This needs the new Rubylight Gamescope package.
- **Rubylight's own Gamescope is updated together with Rubylight.** If you installed the optional Rubylight Gamescope package, updates in the console and the install command now bring its new version along. If a release has none for your distribution yet, Rubylight tells you how to get it later. If it is still an older version after this update, Home shows the command that updates it.
- **HDR streams from GNOME with any monitor.** From GNOME 48 on, Rubylight switches only a monitor to HDR that can show it. With any other, or if the switch fails, the stream now starts in standard color with a notice.
- **GNOME keeps your monitor's own colors.** The wide colors you can choose for a monitor in GNOME 50 now survive a stream, also one in HDR. Before, any change to the displays reset them.
- **Rubylight starts beside another streaming host.** If one already runs on your PC, the first start takes ports and a name of its own and tells you the address of the console. Before, it stopped.
- **The browser's warning, explained when it appears.** The first time the console opens, a notification says why your browser warns and what to choose.

#### Better on the Mac

- **Sharp text on the Mac's virtual display.** It can now show everything at 200%, as a Mac's own screen does, in the exact size of your MacBook, tablet or phone. Choose **200%** under **PC display scaling** in Nightjar or for the virtual display in the console, for all devices or a single one. Rubylight remembers it.
- **Leave HDR on in Nightjar, and your Mac still streams.** A stream of the Mac’s virtual display ended right away when HDR was on. It now starts in standard color, and a notice says how to get HDR. HDR from an HDR screen stays as it was.
- **Volume and mute keys work.** From your device they now set the volume of the Mac's own speakers. They do nothing while a stream keeps those quiet.
- **European keyboards: two keys are no longer swapped.** With a German, French, Spanish, Nordic or similar layout on the Mac, the key beside the 1 and the key beside the left Shift typed each other's characters, `<` for `^` in German.
- **Rubylight notices a permission that was taken away.** Home says so at once, and **Review permissions…** in the menu asks for exactly what is missing, also after you turn keyboard or mouse on later. Until now both kept to what held when Rubylight started.
- **Updates say how they ended.** If an update can't be installed, Home and the menu bar now tell you why. Everything else keeps working while it installs, an update that hangs gives up by itself, and no download is left behind.

#### 40 more fixes

<details><summary><b>Show all fixes</b>: picture, controllers, Linux, Mac and more</summary>

##### Picture and displays

- **The picture goes on when the main display changes.** With a layout that keeps your monitors on, the picture could stand still for the rest of the stream once the streamed display became the main one again, whether Rubylight, another program or you had changed it. This happened with Windows Graphics Capture. Rubylight now notices the move and opens the picture again.
- **The picture rarely turns black when the main display changes.** When the streamed display became the main one again, or another program moved it, Windows often handed over a black picture, and it stayed on your screen until the capture was open again. The last real picture now stays instead. Rubylight also keeps its capture method then: it used to change to Desktop Duplication for some seconds.
- **Streams with Windows Graphics Capture start with it.** Shortly after a virtual display appears, Windows can refuse to capture it for a second or two, and the stream then began on Desktop Duplication. Rubylight now waits up to three seconds until Windows is ready. (#247)
- **No more endless flicker when something keeps switching the streamed display off.** With the Exclusive monitor layout, another program on the PC could switch the stream’s display off again and again, and Rubylight kept putting it back. From the third time within a minute, it now leaves your monitors on and only switches the streamed display back on, after a wait of a few seconds. The stream’s card in the console tells you so, and what to try. A single interruption is over as fast as before.
- **A stutter every few seconds now tells you its cause.** A game in fullscreen can set the streamed display to the stream's own frame rate, and then pictures get lost every few seconds. The stream's card now says so and what helps: borderless instead of fullscreen in the game, or Windows Graphics Capture for this app (#460).
- **HEVC from Intel Arc cards shows a picture.** The card put so much ahead of the first picture that a device did not find it, and the stream ended with “no complete video frame”. Rubylight now asks the card to leave that out, and the new Nightjar finds the picture either way.
- **A virtual display always starts upright.** If you had turned it in Windows, a later stream could begin sideways and in the wrong size, such as 720x1280 instead of 1280x720. Now every stream starts upright. If you turn it while you play, it stays that way, and your own monitors keep their rotation.

##### Playing together

- **Co-op on laptops with two graphics cards shows its picture.** The PC could read a game's window on one card and stream it from the other, so every co-op stream ended after a few seconds. Both now use the same card.
- **Co-op games that start slowly no longer open and close in a loop.** You play as soon as your own game is open, while the PC still starts the others. If yours needs longer, Rubylight tells you so and keeps your place. Other devices can start and stop their own streams meanwhile. The settings now also say that the PC starts one copy of the game per player: for two players, set **Max co-op players** to 2.

##### Controllers and keyboard

- **A second controller stays connected.** If you connected one while the first was in use, it could drop out and come back as a plain Xbox 360 controller, without its gyro, touchpad or light. It now stays what it is, also on a poor connection and with every Moonlight app.
- **Controllers rest in the browser.** They stop vibrating when you open the menu, switch to another window or hide the tab, and stay still there.
- **Mac: controllers let go completely.** When everything is released, a controller’s turning stops and its fingers leave the touchpad too. Its battery level now also shows when it arrives while the controller is still being connected.
- **Controllers work in games on Windows Server.** Windows Server has no driver for Xbox One and Xbox Series controllers, so games didn’t see them ([nightjar#535](https://github.com/RamazanKara/nightjar/issues/535)). Automatic and co-op sessions now use Xbox 360 (works without focus) there, and the console tells you. If you chose one of the other two yourself, Home offers the change with one click.
- **You are told when games can’t see a controller.** On any Windows, Rubylight now checks that each virtual controller really arrives, and says why if it doesn’t.
- **Your device's keyboard keeps following text fields.** A program on the PC that stopped answering could keep the keyboard from opening by itself, even in the next stream. Rubylight now waits only a moment for such a program and goes on with the others. Taps in a full-screen game without a text field no longer ask the game anything.

##### On Linux

- **A game in a private Gamescope display no longer ends Rubylight at its start.** On some Linux PCs Rubylight stopped a few seconds after such a game began and no picture arrived: Linux ended it because the graphics driver took long to get ready. Rubylight now gives the driver that time, and a slow driver can no longer end it.
- **Debian and Ubuntu: Rubylight finds the system's Gamescope.** They install it in a folder that Rubylight's service did not search, so a private game stopped with “Install Gamescope to start this game”. Games in that folder now start too.
- **Private games with the Rubylight Gamescope package alone.** A game in its own Gamescope display now starts when only our package is installed. Before, Rubylight asked for the system's own Gamescope as well.
- **Streams find the desktop after it restarted.** On Sway, Hyprland, niri and COSMIC, the next stream now shows the screen or a single window again when the desktop was started anew, without restarting the host. Games started from then on open there, and the PIN window and Work's question at the PC find it too.
- **Capture stays on the graphics card with NVIDIA.** On Sway, Hyprland, niri and COSMIC, the desktop could hand out pictures in a compressed form that NVIDIA's encoder can't read. Every stream then took a slower way through memory until Rubylight was restarted. Rubylight no longer asks for that form.
- **Pause and play on more Linux systems.** It was missing where the system sets no memory limits for the session, however much memory was free.
- **Smooth scrolling stays smooth and even.** Where Rubylight moves the mouse through the desktop (Sway, Hyprland and niri without access to `/dev/uinput`), a trackpad or a fine wheel now scrolls by exactly the distance you moved, in most programs as far as a plain mouse wheel does, and a plain mouse wheel by whole steps.
- **Your own sound output and microphone come back.** They now return after a stream even when PipeWire restarted during it and needs a while. If you choose another device in the meantime, that one stays.
- **The tray names the right firewall.** When a firewall blocks Rubylight on Linux, the tray no longer blames Windows Firewall.
- **Build a beta on Arch yourself.** `packaging/arch/build.sh` now also makes a package of a beta version, and pacman replaces it with the final release. Keyboard, mouse and controllers of a stream work right after the installation, without a restart.
- **The first stream on Intel graphics starts cleanly on Linux.** After an installation or a driver update, Intel's driver needs almost a second to get ready for the first picture. Rubylight took that for a stuck encoder and started it again. Now it has this ready before the stream begins, and gives the first picture the time it needs.

##### On the Mac

- **The menu bar icon stays after a restart.** On macOS 27, restarting Rubylight from the menu bar or the console, or installing an update, left it running without its icon. It now comes back each time. If your icon is missing, quit Rubylight in Activity Monitor and open it once more.
- **Caps Lock switches once, however long you hold it.** Holding it for more than a quarter of a second flipped it on and off until you let go.
- **Game only is quiet on the Mac too.** With **Game only (stereo)** as the audio source, the game kept playing on the Mac's own speakers during the stream. They are now muted as with System audio, unless you turn on **Keep PC audio playing**.
- **HDR asked for on an ordinary monitor falls back to SDR with a notice**, as a virtual display already does. Before, the picture was sent as HDR although the monitor has none.
- **The privacy curtain on Mac and Linux tries again.** If the monitors couldn’t be covered right after the stream moved to another display, the curtain now goes up on its own a moment later, as it already did on Windows. Until then the console no longer says that everything is covered.

##### Everything else

- **Work is ready after a restart.** If Windows’ Remote Desktop service starts a little later than Rubylight, Work waits for it instead of staying off until you check again.
- **Clearer help when Windows can’t sign you in to Work.** If Windows has no password to pass on, for example after signing in with a PIN, Work says so and tells you what to do. In every other case, the log now has Windows’ own answer, without any names.
- **Play over the internet works on a PC set to IPv6 only.** Before, devices found the PC, but every connection failed. The built-in Tailscale needs IPv4 on the PC: the console now says so and names the setting.
- A pairing request over the built-in Tailscale now says **over Tailscale**, on the PC and in the console. Before, it said the device came from the internet.
- **Rubylight looks for a new version once a day.** Before, it asked every hour and each time your PC started. A frequency you chose yourself stays, and **Hourly** is still there under **Settings → This PC → Updates → Update check frequency**.
- **Beta releases, on and off at once.** Turn the switch on and, with **Automatic updates** on, Rubylight looks for the newest beta right away. Turn it off and no beta is offered any more, not in the console, not in the tray, not in Nightjar. During a stream, it looks as soon as the stream is over.
- **The weekly version is always found.** With Beta releases off, Rubylight asks for the newest full version directly, however many betas came out in between.
- **Betas and Chocolatey get along.** `choco upgrade` leaves a newer beta alone instead of going back to the last full version, and the full version still replaces its own betas.
- **Work and background games survive going back to 8.2.1.** One AMD setting left on its default was saved in a form 8.2.1 doesn't know, and those streams then didn't start there. The default is no longer written into the settings file.

</details>

## New in 8.3.0

**Your Mac is a game streaming host now.** Rubylight 8.3.0 streams your games and your whole desktop from a Mac with Apple silicon, just as it does from Windows and Linux. And everyone gets quicker starts on slow connections, fewer freezes on busy Wi-Fi and more to choose yourself.

- **The first Mac host.** Your library appears on its own, on a virtual display in your device’s size and refresh rate.
- **Slow connection, quick start.** On a simulated 9 Mbit/s line, the first picture came after 0.6 seconds instead of 2.3.
- **Voice chat without Steam.** Rubylight brings its own microphone to Windows, and a test that shows whether it arrives.
- **Playnite Fullscreen on your home screen,** right beside Steam Big Picture.
- **A bigger, smoother Linux.** Stream a monitor that’s off, choose your Gamescope, and see clearer HDR and smoother capture on KDE Plasma.
- **A new version every week,** and a beta every day for the curious.

**Get Nightjar 8.3.0 with it:** some of this needs both. It brings five new looks, a connection check while you choose a game, controls below the picture and your own actions in the Control Center. [See what’s new in Nightjar](https://github.com/RamazanKara/nightjar/releases/tag/v8.3.0).

#### Thank you!

Thanks to [**Karan Misra**](https://github.com/kidoman) (@kidoman), who wrote the Mac host and brought it to Rubylight ([#397](https://github.com/RamazanKara/Rubylight/pull/397)). Streaming from a Mac exists because of this work.

Thanks to [**Jason Tsorlinis**](https://github.com/jtsorlinis) (@jtsorlinis), who added the switch that turns Remote Monitor off ([#469](https://github.com/RamazanKara/Rubylight/pull/469)).

Thanks to **Eric Zhang** (@bit24, [#467](https://github.com/RamazanKara/Rubylight/pull/467)). Their stream simulator tests Auto bitrate against 62 kinds of networks.

**Your reports made this version better:**

- [@Furazum](https://github.com/RamazanKara/Rubylight/issues/466) for the build log that showed why the virtual display driver failed on Linux 7.4, [@Shazb0t](https://github.com/RamazanKara/Rubylight/issues/460) for the report about frame rate drops, [@cliwen21](https://github.com/RamazanKara/Rubylight/issues/459) for tracing how one failed check took HEVC and HDR away and for a fix that keeps text suggestions inside the text field ([#478](https://github.com/RamazanKara/Rubylight/pull/478)), [@christantoan](https://github.com/RamazanKara/Rubylight/issues/458) for asking for 4:3 sizes for classic games, and [@Dur-K](https://github.com/RamazanKara/Rubylight/issues/476) for the logs of a wired TV box that showed why a pacing rate didn’t count.
- [@razz2234](https://github.com/RamazanKara/Rubylight/issues/465) for the reports about resuming a game and starting with Windows, [@EarthCity](https://github.com/RamazanKara/Rubylight/issues/462) for finding out why updates failed behind a proxy, and [@himynameismate](https://github.com/RamazanKara/Rubylight/issues/332), @tapiokapudding, @Smiie-2 and @MuiPicante for testing Work again and again until its messages could name the cause.
- [@9SpeedRoll and @Zayr64](https://github.com/RamazanKara/Rubylight/issues/32) for the measurements on a Switch and AMD cards that showed how constant bitrate overshoots and why a planned keyframe can cost a picture.
- [@luchoarielramirez](https://github.com/RamazanKara/Rubylight/issues/383) for the logs from a Radeon RX 570, [@VirtualGIT20](https://github.com/RamazanKara/Rubylight/issues/226) for the report about sound that stayed away after reconnecting, and [@Soladus](https://github.com/RamazanKara/Rubylight/issues/329) for asking for clearer options.

Nightjar 8.3.0 has changes by **Kamil Postrożny**, **Slowie**, **cliwen21** and **NickMagic25**. [Its notes](https://github.com/RamazanKara/nightjar/releases/tag/v8.3.0) say what they made.

#### A new version every week

- **Weekly, for everyone.** From now on, Rubylight and Nightjar get a new version every week. You no longer wait long for a fix.
- **Daily, for the curious.** Beta releases come out every day with the newest features and fixes. Expect a rough edge now and then: they’re made for experienced players who don’t mind one. Turn on **Settings → This PC → Updates → Beta releases**, and Rubylight offers them to you. Turn it off, and you go on with the next weekly version. Nightjar has the same switch.

#### Stream from a Mac

- **Your Mac games on every screen.** Rubylight runs on Macs with Apple silicon and macOS 13 or later. Play in Nightjar, Moonlight or a browser, or use the whole desktop. Thanks to **Karan Misra** (@kidoman, [#397](https://github.com/RamazanKara/Rubylight/pull/397)).
- **A display that fits your device.** The Mac creates a virtual display in your device’s size and refresh rate. Your own arrangement returns when the stream ends.
- **Your library is already there.** Games from Steam, Epic, GOG and Heroic appear on their own.
- **Sound, keyboard, mouse and clipboard** work right away. Controllers with rumble, gyro and touchpad need the free app [MacUSBIP](https://github.com/RamazanKara/Rubylight/blob/main/docs/macos.md#controllers).
- **A picture as good as your Mac can make it.** Its own chip encodes H.264 and HEVC, and AV1 on a Mac that can encode it. HEVC also carries 10-bit color, full color (4:4:4) and, on macOS 15 or later, HDR from an HDR screen. On a virtual display, a device that asks for HDR gets 10-bit color without HDR.
- **Quick at high resolutions and 120 fps.** The Mac hands its screen straight to the video encoder, so pictures leave sooner. Nightjar gets this with its standard color settings when the stream has the size of the display and HDR is off.
- **Installing it.** Drag Rubylight to Applications, or run `brew install --cask ramazankara/tap/rubylight`. macOS stops it the first time, because Apple hasn’t notarized the app: choose **Done**, then **Open Anyway** under **System Settings → Privacy & Security**. Rubylight then explains the two permissions it needs, for the screen and for keyboard and mouse. [Stream from a Mac](https://github.com/RamazanKara/Rubylight/blob/main/docs/macos.md) has every step.
- A microphone, surround sound and pen input aren’t available when you stream from a Mac.

#### Play your way

- **Playnite Fullscreen has its own tile.** On Windows, it appears beside Steam Big Picture when Rubylight finds Playnite, no plugin needed. Browse with your controller and start a game, and the stream goes back to Playnite afterwards.
- **4:3 for classic games.** The virtual display on Windows offers 4:3 fullscreen sizes such as 1440×1080 on a 1080p stream, with black bars at the sides (#458).
- **Turn the tablet, and the black bars go.** If a stream started with the device held upright, the virtual display takes the wide shape as soon as you turn it. If you want an upright desktop during the stream as well, choose **Match device** under **Settings → Picture → Streamed display → Display rotation**.
- **Your device’s microphone without Steam.** On Windows, install USB audio and haptics support in Setup, and Rubylight brings a microphone of its own. If Steam Streaming Microphone is there, Automatic keeps using it. To always use Rubylight’s, choose **Rubylight Microphone** in **Sound & controls**.
- **Test the microphone before the voice chat.** **Sound & controls** sends a test signal to the virtual microphone and shows whether it arrives and how loud. The test stays on your PC.
- **Constant frame rate.** With **Picture → Frame pacing → Constant**, Rubylight sends at your device’s full rate even when the desktop is still or a game runs slower. You can switch during a stream. It uses more bandwidth and power. Automatic stays the default.

#### Faster starts, fewer freezes

- **Slow connections: a quicker, cleaner start.** When most of the first pictures arrive broken, **Auto** lowers the bitrate sooner. On a simulated 9 Mbit/s line, the first picture came after 0.6 seconds instead of 2.3, and the picture froze for half a second instead of 2.2 in the first three seconds. A single brief gap no longer costs quality.
- **The right bitrate from the first picture.** Nightjar can check your home connection while you choose a game. If the quality you asked for is too much for it, the video starts lower and rises as far as the network allows. On a simulated 9 Mbit/s line, the picture stood still for 0.19 seconds over the whole start instead of 1.07.
- **Quicker start with a frame rate limit.** If RivaTuner limits your game, picture and sound now get ready while the limit is being set. In our measurements with such a limit, the first picture left the PC after 0.4 seconds instead of 0.75.
- **Fewer delays when a stream starts.** Rubylight puts your new stream ahead of its own encoder checks, and Windows skips a sound device check when your monitors stay on.
- **Wi-Fi: fewer freezes when it gets busy.** Rubylight can lower the quality sooner when pictures start arriving late, and raises it again when the connection recovers. After an early hiccup, pictures reach you quickly again within seconds. Update Nightjar too.
- **Cable: back to full pace.** After brief congestion, large pictures reach you sooner again, also in long sessions.
- **Unfold the phone, keep the smooth picture.** When the stream changes its size, Rubylight remembers how much your connection could carry.
- **Copy and paste without a stutter.** Large pictures and files share the speed limit for file transfers while anyone streams, and controller feedback gets through in between. A large copy can take longer, and the stream shows how far it is.
- **Several people, one screen.** On Windows, viewers with and without HDR can share the virtual display without recording it twice. When someone joins, nobody waits for the new player’s devices, and a slow mouse, keyboard or touchpad driver is less likely to delay the others.

#### A better picture

- **AMD: a constant bitrate that stays constant.** The constant bitrate modes now limit bursts, so a busy scene no longer sends far more than you chose. Such scenes can lose some detail. **Strict buffer limits** still turns this on or off, and the default mode is unchanged (#32).
- **NVIDIA: smoother gradients with AV1.** 10-bit streams without HDR now keep the extra shades of skies and shadows all the way to the encoder. This uses more graphics memory.
- **Fewer interruptions in long HEVC streams on Windows.** Rubylight now does its planned picture refresh while the picture stands still, when it can (#32).

#### New on Linux

- **Stream a monitor that’s off.** Select it anyway, or let your preparation commands switch it on. Rubylight waits for its picture before the game starts. If it never appears, the message names the displays you can use.
- **Smoother capture on KDE Plasma.** Screen sharing and virtual displays follow the screen’s refresh rate more closely, and the pointer keeps moving while the game is still drawing.
- **Clearer HDR, truer colors.** Small highlights stay bright when an HDR desktop is made smaller for your device, and HDR text has fewer colored edges. This applies when Vulkan converts the picture on the graphics card, and can take more of its time.
- **Choose your Gamescope.** **Settings → Games → Gamescope to use** decides between Rubylight’s own and the one of your system.
- **Stream first, or game first.** When a game fills the graphics card, **Settings → Expert → GPU priority of the stream** decides who goes first in a PyroWave stream.
- **A frame limit for Steam games.** If Steam was already open, a game could start without it. **Settings → Picture → Frame limiter** now has the launch option for it, ready to copy.
- **Closed ports, named.** The console checks every streaming port and shows the command that opens a closed one in ufw or firewalld.
- **An easier first evening.** The installer explains how to pair your first device and where to go on after a restart.

#### Your PC, your rules

- **A privacy curtain you can rely on.** It counts the monitors it covers and warns you in the stream if one is uncovered. With **Require full monitor coverage**, a stream only starts when all are covered, and ends if one stays uncovered for three seconds.
- **Guests stay guests.** Someone who joins your game can’t start another one, run PC commands, transfer files, change settings or manage guests, even if their device usually can. When they disconnect, only their own stream ends.
- **Start with the PC, or don’t.** Choose in **Settings → This PC → Sleep and wake** whether Rubylight starts with Windows, or when you sign in on Linux (#463).
- **Remote Monitor can go.** Turn off **Settings → Picture → Remote monitors → Remote Monitor app entry**, and it disappears from every device’s list. Thanks to **Jason** (@jtsorlinis, [#469](https://github.com/RamazanKara/Rubylight/pull/469)).
- **A maximum bitrate that counts at once.** Change it during a stream, and the stream follows. Remove it, and the full picture quality comes back.
- **Only settings your PC can use.** AMD settings for a device show only with an AMD card, and the encoder list leaves out makers whose card you don’t have. What you already chose stays visible.
- **Settings that need a restart** have a small warning badge now (#329).
- **An idle PC gets more rest.** Rubylight wakes the processor less often while nobody is streaming.

#### 34 fixes

<details><summary><b>Show all fixes</b>: picture, displays, sound, Linux and more</summary>

##### Picture

- **Dolby Vision and HDR Vivid: the whole picture flickers in brightness.** A tiny highlight or a moving shadow edge could change the brightness of everything. It’s now far less likely to ([nightjar#521](https://github.com/RamazanKara/nightjar/issues/521)).
- **HEVC and HDR are gone until Rubylight restarts.** If a video format fails its check at startup, Rubylight tries it again while no one is streaming. When only the 8-bit check fails, Nightjar can still use HEVC with HDR (#459).
- **Large pictures arrive too late on some wired TV boxes, although you set a packet pacing rate.** The rate you set counts for every normal picture again. Only repair pictures still leave more gently, and **Off** no longer slows any picture for a device’s small receive buffer ([#476](https://github.com/RamazanKara/Rubylight/issues/476)).
- **NVIDIA: one slow viewer freezes the picture for everyone.** Rubylight no longer waits for the slowest one.
- **NVIDIA: Lowest Latency still used the slower two-pass mode** if an older profile had **High refresh** on.
- **NVIDIA: AV1 sends far more than the bitrate you chose.** Grainy pictures could take two to almost five times as much, which cost pictures on a tight connection. AV1 now stays close to your bitrate there and encodes a little faster. In 4K, dark scenes can still go over it, by a third to a half in our tests and for a moment further. If that’s too much for your connection, set **NVIDIA NVENC → Multi-pass encoding** to **Full resolution**: dark scenes then stay within the bitrate, and each picture takes a little longer.
- **Two graphics chips, and the wrong one is asked.** Rubylight now checks video formats on the card that streams the virtual display, and warns you before playback if another screen’s card can’t start the format.
- **Features missing after the PC starts.** If the graphics driver was still starting, Rubylight checks again when it’s idle. RTX video features and sharper colored text come back without a restart.
- **PyroWave is missing at the Windows sign-in screen.** Rubylight remembers that it worked until the graphics card, its driver or Rubylight changes ([nightjar#518](https://github.com/RamazanKara/nightjar/issues/518)).
- **HEVC from Intel graphics never shows a picture.** If data arrives but no complete picture, the stream card now suggests AV1 or H.264. Your choice stays as it is (#454).
- **A game’s own display settings had no effect** when you had chosen a different display before. **Reset** also clears settings left by older versions.

##### Displays and games on Windows

- **The PC can’t be reached because the display driver stopped answering.** It stays reachable now. Rubylight checks the driver again and restarts the virtual display once if it stays silent.
- **After a disconnect, the game stays on the PC’s own monitor.** When you resume, Rubylight brings its windows back to your stream. If someone used the PC in the meantime, the windows stay where they are (#465).
- **Your stream ends when you come back to it, because another device started the game.** Your device now returns to its stream, also after a lost connection.
- **Pause and play: the second game keeps the first one’s display and frame rate limit, or is silent at the PC.** It gets its own now. Back in the first game, its window is on the stream again.
- **The virtual display comes back although you turned it off for one device.** An old setting saved with a game no longer turns it on again.
- **One graphics card is listed twice.** The copy made by a virtual display is hidden. Two cards of the same model both stay (#383).

##### Sound, microphone and clipboard

- **Some games are silent in surround after Rubylight starts.** Rubylight now refreshes its virtual speakers once after each start, while nothing plays on them. If a game still starts silent, please tell us (#226).
- **Pictures and files copied on a device don’t arrive over a slow connection.** They do now. A copy only stops when the device goes quiet, disconnects, loses its permission or copies something else.
- **Text suggestions show text from around the field.** With **Send text context for suggestions** on, Chrome could add words from the page around the text field. Only the field’s own text is sent now. Thanks to **cliwen21** (@cliwen21, [#478](https://github.com/RamazanKara/Rubylight/pull/478)).
- **Clipboard images or file transfers, switched during a stream, only worked in one direction.** The change now counts both ways, without a reconnect.
- **Linux: a second player hears nothing, or cuts off the first one’s sound.** Both hear the game now, also with surround.
- **Linux: regular gaps in voice chat** when the PC’s sound system worked in large blocks.
- **A recording with a DualSense microphone gets out of step** after the PC has been running for days.

##### On Linux

- **After sleep, the graphics card no longer encodes.** Rubylight opens the encoder again when the PC wakes up. Some unused graphics cards can also go to sleep again.
- **The desktop’s compositor restarts, and picture and controls are gone.** Rubylight finds the screen and windows again and reconnects your controls.
- **The virtual display driver doesn’t build on Linux 7.4.** It does again. If a build fails, the console points to the log (#466).
- **Long HEVC streams freeze on older players.** They keep playing.
- **AMD: a Gamescope stream freezes the graphics card.** Rubylight skips a startup step that may have caused it. If a card’s video still stops responding, only streams on that card pause: switch cards, or choose **Try again** on Home.
- **Pen: shading goes in the wrong direction.** It follows the way you lean the pen.

##### Everything else

- **Updates and covers don’t load behind a company proxy.** Rubylight now trusts the certificates your system trusts and uses the proxy set by hand in Windows (#462).
- **Work can’t sign in, and nothing says why.** Its message now tells a failed connection from a failed sign-in, and says when another program handles Remote Desktop (#332).
- **Private networks asks for a restart that doesn’t help.** When Rubylight only listens on the PC itself, the page now says so.
- **Rubylight could crash when you quit it while covers were loading.**

</details>

<details><summary>Under the hood</summary>

- The host time shown in Moonlight now covers everything from capturing a picture until it is ready to send. The number can look higher than in 8.2, but the stream is not slower (#32).
- The poster and the console show the shortcut that dismisses the privacy curtain. With the default shortcut, one press also stops AI control.
- With **Fixed grid**, or when a new picture is due while the encoder is busy, picture timing is more precise and uses slightly more CPU.
- On your home network, the stream keeps its Wi-Fi settings when only the network port changes. Over the internet, Rubylight checks the new connection afresh.
- Rubylight tells an updated Nightjar when someone asks to join, so Nightjar no longer asks every two seconds.
- The guide explains how fast Rubylight sends over Wi-Fi (#32).
- On a Mac, Homebrew updates the app with `brew upgrade --cask --greedy rubylight`. End your stream first. To remove it, turn off **Start at login** and run `brew uninstall --cask rubylight`.

</details>

## New in 8.2.1

**Rubylight 8.2.1 makes streams from Intel graphics clearer and lighter on Wi-Fi, keeps your choice of monitor and virtual display, and fixes pairing after the PC's address changed.** Update Nightjar too: 8.2.1 remembers the sound buffer that suited each PC and brings surround sound back after a TV changes its display mode.

#### Thank you!

Thanks to [@Niz09090](https://github.com/RamazanKara/Rubylight/issues/454) for the support bundle that showed where the bitrate of an Intel Arc card went.

Thanks to [@jun182](https://github.com/RamazanKara/Rubylight/issues/450) for asking for stick touch from movement beside the on-screen Steam Controller controls, [@ludipraxa](https://github.com/RamazanKara/Rubylight/issues/406) for testing controllers in Nucleus Co-op again and again until the missing switch was found, and [@ironicsoul9](https://github.com/RamazanKara/Rubylight/issues/439) for tracing what RPCS3 reads from a virtual DualSense.

Nightjar 8.2.1 has changes by **Cliwen21**, **donny110**, **Kamil Postrożny** and **mightymietz**. [Its notes](https://github.com/RamazanKara/nightjar/releases/tag/v8.2.1) say what each of them made.

#### What’s new

- **Clearer AV1 from Intel graphics.** While a video or a busy game played, the encoder could leave more than half of the bitrate unused. AV1 now gets the larger bitrate buffer that H.264 already had (#454).
- **Less Wi-Fi traffic from Intel graphics.** The stream no longer carries the padding the encoder adds to keep its bitrate constant. That could be more than half of what was sent.
- **Stick touch beside the on-screen controls.** **Stick touch from movement** also works for a controller's own sticks while Nightjar's on-screen **Steam Controller controls** are on. Update Nightjar too (#450).

#### Fixes

- **HEVC from Intel graphics never shows a picture.** If a device keeps asking for a first picture, the host now opens the encoder again in a simpler way within a few seconds, without the older pictures it keeps for repairs. If HEVC still shows nothing, please send a new support bundle (#454).
- **The stream comes back on another monitor.** This happened when a stream names its monitor and that monitor was unplugged and plugged in again while the device was away.
- **A device's virtual display setting beats the game's custom one.** What you choose for a game under **Custom for this game**, or for one device under **Per device**, counts again. This broke in 8.2.0. A device's own setting still wins over **Virtual display** in the game's **Display** section, except **Always**.
- **A virtual display appears although you chose Off.** An older “force virtual display” switch could still be saved out of sight. The console now shows it as the game's or device's **Virtual display** setting, a new choice replaces it, and **Use default** clears it.
- **“Show a new code” fails after the PC's address changed.** With the pairing page left open, it and **Try again** kept saying “is not an address of this PC” until you reloaded the page.
- **The wrong frame rate cap after a display switch.** Rubylight could save the previous screen's refresh rate and cap the next stream's game at it.
- **A “Display refresh” warning although nothing is wrong.** It could show for a virtual display that matched the device's own refresh rate.

#### Guides

- **Nucleus Co-op lists no controllers with “Xbox 360 (works without focus)”.** The [guide](../docs/nucleus-coop.md) now names the switch that works: right-click the game in Nucleus Co-op and choose **Assign Gamepads By Index**. The one in its settings leaves games alone that it already knows (#406).
- **RPCS3 logs a “wrong size” for the virtual DualSense.** [Troubleshooting](../docs/troubleshooting.md#rpcs3-says-a-dualsense-report-has-the-wrong-size) explains the message and which controller type to choose if a program refuses the controller over it (#439).

<details><summary>Under the hood</summary>

Support bundles show what Quick Sync put into the first HEVC picture and how much of the AV1 bitrate went to picture detail. The sender's packet pool, the NVENC picture completion and the AMF unit recorder lost duplicate code without changing what they do.

</details>

## New in 8.2.0

**Rubylight 8.2.0 is a major release across Windows and Linux — adding launch-time monitor selection, exact fractional refresh-rate matching on Windows, direct Tailscale pairing and multi-ZeroTier private networks, a SteamOS/Linux Decky Loader plugin, faster GPU capture and encoding defaults, lower idle memory use, and a noticeably snappier web console.** Update both Rubylight and Nightjar together to keep direct internet punching and Remote wake relay working over OpenDHT; local network, IPv6, forwarded IPv4 ports, Tailscale and ZeroTier keep working across versions.

#### Thank you!

Thanks to **Jonathan LoBue** (@jlobue10, [https://github.com/RamazanKara/Rubylight/pull/432](https://github.com/RamazanKara/Rubylight/pull/432)). A background game can now keep running when another stream connects an Xbox 360 (works without focus) controller.

Thanks to [@fxxxsxxxxxx](https://github.com/RamazanKara/Rubylight/issues/418) for reporting the virtual keyboard numeric keypad issue on PCs without a mouse, [@Roxburn](https://github.com/RamazanKara/Rubylight/issues/425) for reporting the Workstation isolated-playback false conflict with onboard motherboard audio, [@ludipraxa](https://github.com/RamazanKara/Rubylight/issues/405) for reporting [split-screen Steam/launcher matching](https://github.com/RamazanKara/Rubylight/issues/405) and [controller type setup](https://github.com/RamazanKara/Rubylight/issues/406), [@ironicsoul9](https://github.com/RamazanKara/Rubylight/issues/438) for tracing [idle DualSense disconnects](https://github.com/RamazanKara/Rubylight/issues/438) and [WPF software rendering in child sessions](https://github.com/RamazanKara/Rubylight/issues/440), and [@Dur-K](https://github.com/RamazanKara/Rubylight/issues/291) for testing virtual display modes.

#### What’s new

- **Pick which monitor to stream before the game starts.** Paired Nightjar devices with launch and keyboard permission can list your PC’s active displays and pick a monitor right before launching — without changing any saved setting or overriding virtual-display rules. Joined guests follow the chosen display and live monitor switches automatically, and an unavailable monitor falls back cleanly with a notice.
- **Exact refresh-rate matching on Windows.** A client screen listed as 120 Hz may really refresh at 119.73 Hz, causing a periodic extra frame from a 120 fps cap. Just like on Linux, Rubylight now measures each paired device’s real screen rate during streaming and remembers it: from the next stream on, RTSS caps games at that exact fractional rate and the virtual display runs at a clean multiple of it (without touching a running game or overriding a manual limit).
- **Direct Tailscale pairing, multiple ZeroTier networks and OpenDHT away play.** Pair directly from Nightjar over Tailscale (including away from home), join multiple ZeroTier networks with per-network subnet-route control without altering your default internet route, and use OpenDHT (`bootstrap.jami.net:4222`) with encrypted rotating records for direct internet punching and Remote wake relay.
- **Manage the Linux host in Gaming Mode (Decky Loader plugin).** Releases now ship an optional Decky Loader plugin (`rubylight-decky.zip`) so you can start, stop or restart Rubylight, pair by PIN or QR code, inspect live stream details and disconnect viewers straight from Quick Access.
- **Snappier, sharper web console and routing previews.** Repeat sidebar switches render immediately without blocking rapid clicks, Settings search skips off-screen work, idle animations pause off-screen, Home live stream cards/shelves/phone layouts are sharper, and routing previews show your display, capture method, graphics card, encoder and audio path together before you save.
- **Background games beside another stream’s controller.** With **Games in the background** on, new streams’ **Xbox 360 (works without focus)** controllers stay in the PC’s Windows session so a background game can keep running. Reconnect existing controllers to apply the change. Programs that read controllers through a Windows service may lose access, and other controllers or audio-device changes can still stop the game. Thanks to **Jonathan LoBue** (@jlobue10, https://github.com/RamazanKara/Rubylight/pull/432).

#### Web console, settings and usability

- **Cleaner host settings with automatic migration.** Paired settings fold into single controls (`dd_snapshot_restore_hotkey`, `auto_dualsense_features`, `nvenc_twopass = below_120`, `remote_takeover_confirm` **Only when quitting**, `virtual_display_mode`), **RTX Video** uses NVIDIA’s discrete Level 1–4 tiers, Stream DVR shows estimated RAM and replay length, and existing configs and overrides migrate automatically. *(DualSense note: if only one of `motion_as_ds4` and `touchpad_as_ds4` was enabled, both now use automatic emulation; turn off `auto_dualsense_features` to disable both.)*
- **Inactive settings stay recoverable and keyboard focus stays put.** Disabled host settings remain visible and resettable, host-wide display controls stay editable, Undo returns focus cleanly when an inactive row clears, and page scrolling stays steady when actions appear or disappear.
- **Smarter Games library and split-screen setup.** Games remembers your search, filter and sort order, matches titles without accents or punctuation, copies alternate PC addresses in one click, and matches Steam and launcher-imported games by install folder automatically in **Play together → Set up split screen** (with clearer Program Files and UAC notes).
- **Clearer Private networks and Home polish.** Private networks uses the console’s own design controls, explains provider-specific routing and membership limits, keeps setup gated through restart, and preserves keyboard/TV focus after removal. Home keeps long stream states and clip play marks readable across desktop and phone screens.

#### Performance, picture and sound

- **Faster Windows GPU conversion and queue defaults.**
  - **Direct RGB on virtual displays:** On Windows 11 24H2 and later, **Automatic** now tries D3D12 with direct conversion by default to save GPU work at high resolutions. If a driver stutters or shows a black picture, try **D3D12, copy only** under **Settings → Expert → Capture**, then **D3D11**. Saved choices still apply.
  - **Zero-copy NVIDIA 10-bit 4:4:4 beside the game:** Native HEVC 10-bit 4:4:4 now converts on a separate compute queue by default using a shared D3D12 linear buffer into CUDA (cutting an extra GPU copy) to reduce stalls when a game fills the GPU, with clean retry/fallback when a linear target is refused. Waiting before the CUDA handoff can add slight delay; turn off **Prepare NVIDIA 10-bit 4:4:4 beside the game** under **Settings → Expert → NVIDIA NVENC** if needed.
  - **Frame Warp separate analysis:** Motion analysis now runs on a separate queue by default so color conversion starts sooner; a busy queue can skip motion measurements. Set `frame_warp_separate_analysis = false` in the configuration file to share the queue again.
- **Smoother live bitrate changes and encoder efficiency on Linux.** Linux VA-API streams now change bitrate in place without restarting the encoder or emitting a burst keyframe, applying small adjustments too. Linux NVENC pipelines two pictures in flight for steadier frame pacing, and eligible 10-bit SDR AV1 streams convert 8-bit NV12 input inside the encoder (halving conversion writes while keeping full P010 precision for HDR).
- **Lower idle RAM usage.** The host releases idle memory and worker threads after startup codec checks and finished streams, freeing roughly 25 MiB at idle in automatic mode and 125 MiB in software mode in our measurements.
- **Lower host CPU overhead.** Once the client’s refresh rate is known, per-frame phase tracking drops to near-zero cost. The host also skips repeated background-game XInput updates, does less work on AMD H.264 recovery frames and packet feedback, reuses Linux software encoder buffers, lets Quick Sync capture overlap system-memory pixel copies, and keeps input polling responsive during waits.
- **Faster encrypted video, high-rate input and surround audio.** GF(2^16) streams encrypt large frames during parallel packet assembly; direct mouse, controller and motion input reuses receive slots and skips an extra ENet packet copy; host surround mixing, 5.1 Night Mode, surround resampling and passthrough audio assembly use significantly less CPU with identical output; and Windows batches dirty-region reads and reuses D3D12 conversion buffer addresses.

#### Fixes

- **Numeric keypad with the virtual keyboard on PCs without a mouse.** Rubylight no longer enables Windows Mouse Keys while a stream uses the virtual keyboard, so numpad keys work normally (#418).
- **Virtual PlayStation controllers stay connected while idle.** Virtual DualSense and DualShock 4 controllers keep sending periodic reports while resting so games keep the pad connected between presses (#438).
- **No stuck keys across desktop transitions.** Partial synthetic modifier chords and refused key releases during Windows desktop or UAC transitions send compensating releases immediately and retain still-refused releases for disconnect cleanup.
- **Workstation audio check with onboard adapters.** The isolated playback check no longer flags a false conflict when your PC’s speakers, headphones or microphone share the computer container with Steam Streaming Speakers (#425).
- **WebRTC negotiation and network roaming.** Rebuilds WebRTC offers cleanly when pending media and data channels share a MID, bounds offer waits, and discards stale UDP tails when a client roams networks.
- **Linux audio, GPU fences and touch.** Linux audio capture sizes its backlog threshold from the observed PipeWire graph quantum so large 2048-frame buffers are no longer trimmed; Vulkan and Linux surface paths keep busy resources fenced on failed waits; and touch/pen tracking IDs stay unique across wraparound without per-move display-name allocations.
- **Console reliability, private-network hardening and Windows recovery.** Changing pairing access invalidates previous QR codes and links immediately; single-address Windows binds isolate per-peer Tailscale lockout buckets cleanly; overlapping console status checks share one coordinator; Stream Doctor ignores stale averages; late-arriving virtual display drivers get a full minute before repair; interrupted-update recovery restarts a previously running host on failed verification; and reconnecting a disabled display resets its restore timer.

<details><summary>Under the hood</summary>

Host video encoding reuses output buffers across submission, polling and handoff, and end-of-stream logs report Quick Sync system-memory readbacks, UDP GSO fallback batches, compute demotions and shared capture fallbacks. ARM64 Linux hosts use vectorized AArch64 NEON kernels for GF(2^8) Cauchy FEC encoding. GPU device recovery models restart, fresh-capture and output phases explicitly, and Quick Sync teardown retains shared resources when a D3D11 copy fence signal fails. Retired legacy host knobs (`pyrowave_critical_fec_percentage`, `limit_framerate`, `nvenc_h264_cavlc`, `amd_coder`) migrate cleanly on load, and `docs/workstation-mode.md` documents WPF software rendering in child sessions.

</details>

## New in 8.1.7

**Rubylight 8.1.7 is a major performance and low-latency release — built to keep streams smooth and responsive even when your GPU is pushed hard.** Headline upgrades include off-queue GPU pipelines for Radeon (Direct RGB with HDR dynamic metadata and faster virtual-display cadence), Intel Quick Sync, and NVIDIA 10-bit 4:4:4, targeted Windows and Linux encoder/Vulkan optimizations, a separate compute analysis queue for Frame Warp, faster packet pacing and capture recovery, plus built-in Tailscale and ZeroTier, two Windows games on one TV and per-device game list limits. The Windows encoder and 10-bit 4:4:4 paths were tested and optimized on Google Cloud Compute Engine (datacenter L4) and the Linux encoder and Vulkan paths on Google Colab (datacenter T4).

#### Thank you!

Thanks to **Randy Kim** (@rhkim1292, [#417](https://github.com/RamazanKara/Rubylight/pull/417)). Welcome, Randy! Your first contribution helps a physical display keep its resolution and refresh rate.

Thanks to **Don** (@donny110, [#385](https://github.com/RamazanKara/Rubylight/pull/385)). You can now limit game lists by source and device.

Thanks to [@razz2234](https://github.com/RamazanKara/Rubylight/issues/387) for reporting outdated game lists and [custom scaling](https://github.com/RamazanKara/Rubylight/issues/419) that didn’t reach the stream.

Thanks to [@jun182](https://github.com/RamazanKara/Rubylight/issues/411) for suggesting the stick touch setting and [@str8spir](https://github.com/RamazanKara/Rubylight/issues/410) for requesting button combinations on back grips.

Thanks to [@what9000](https://github.com/RamazanKara/Rubylight/issues/291) for reporting uneven playback and [@Dur-K](https://github.com/RamazanKara/Rubylight/issues/291#issuecomment-8094444018) for testing with a small receive buffer and [comparing the results across versions](https://github.com/RamazanKara/Rubylight/issues/291#issuecomment-8137281911).

Thanks to [@himynameismate](https://github.com/RamazanKara/Rubylight/issues/332) for reporting trouble signing in to Work and [@tapiokapudding](https://github.com/RamazanKara/Rubylight/issues/332#issuecomment-8129995753) for the status 2055 report and [follow-up](https://github.com/RamazanKara/Rubylight/issues/332#issuecomment-8130572562).

#### What’s new

- **Tailscale and ZeroTier built in.** On Windows x64 and Linux x64, turn on **Play over the internet** in both apps, then restart Rubylight when it asks. Join a network under **Settings → Network → Private networks** in the console opened on the PC itself and the same one in Nightjar. Once both show an address, connect once at home. Tailscale keys expire after 180 days by default; choose **Sign in again** then, or disable key expiry in Tailscale. No system VPN is needed. A relay can add delay and use more data.
- **Two games on one TV.** In **Games → Add games**, save two games side by side or one above the other. Pick games that start from their own .exe, without a launcher. Start the pair from Nightjar. Players share the picture and sound in one Windows session. Both games need resizable windows and separate controls that work in the background. Two-game pairs can’t be paused with Quick Suspend.
- **Shorter game lists.** Under **Settings → Games → Game list limits**, set a limit for each source and a total for Nightjar Home and Moonlight. You can override the total for a paired device. Manual entries and the running game don’t count. Your library and permissions stay the same.
- **Automatic settings.** Adjust individual choices in each group and see which ones you’ve overridden. Reset error correction or the display restore delay to let Rubylight adapt again.
- **Larger menus in older games.** On a virtual display, choose a lower resolution in games that support fullscreen mode switching while your desktop stays at native resolution. Rubylight offers 75% and 50% sizes where they fit, including 1512×945 on 3024×1964 displays.
- **Private games on Linux.** The optional [Rubylight Gamescope package](../docs/linux.md#gamescope) adds HDR and fractional refresh rates and is attached to the release downloads when its builds pass. HDR and frame pacing need Vulkan loader 1.3.296 or newer — on Ubuntu 24.04, Vulkan games using the system loader get neither, while Steam games in a current Steam container bring their own. A game using V-Sync reaches the stream sooner.

#### Performance, picture and sound

- **Optional: Direct RGB virtual displays for Radeon cards.** Rubylight’s display driver can now prepare the picture for the encoder itself instead of copying it first, including with **HDR dynamic metadata** computed on the GPU and with faster virtual display refresh rates. This is meant to save AMD Radeon cards work at high resolutions. It is off by default: choose **D3D12, direct conversion** under **Settings → Expert → Capture → D3D12 for virtual displays**. It needs the display driver of this version and one streaming device; otherwise the stream uses the copy as before, and **Stream details** says why. Intel cards always use the copy.
- **Clearer choices for D3D12 for virtual displays.** On is now called **D3D12, copy only** and Off is called **D3D11**. Automatic and your saved choice work as before. If a stream stutters or stays black, try **D3D12, copy only** first, then **D3D11**. If you typed `virtual_display_d3d12 = enable` into the settings file by hand, that word now means direct conversion; write `enabled` to keep the copy.
- **Optional: Intel Quick Sync conversion beside the game.** **Prepare Intel pictures beside the game** under **Settings → Expert → Encoder** has pictures for Quick Sync converted apart from the game’s own graphics work, writing straight into the shared texture when the driver supports it and falling back to one extra copy otherwise. It is off by default. Try it if the stream stutters while a game fills an Intel graphics card, and turn it off if it doesn’t help or colors look wrong. If the card or its driver can’t do it, the stream goes on in the usual way and shows the reason.
- **Optional: NVIDIA 10-bit 4:4:4 beside the game.** **Prepare NVIDIA 10-bit 4:4:4 beside the game** under **Settings → Expert → NVIDIA NVENC** converts HEVC pictures with native 4:4:4 color in HDR or 10-bit apart from the game’s own graphics work, reusing cached CUDA external memory and GPU semaphores to cut per-frame overhead. It is off by default. Try it if such a stream stutters while a game fills an NVIDIA card, and turn it off if it doesn’t help or colors look wrong. If the card or its driver can’t do it, the stream goes on in the usual way and shows the reason.
- **NVIDIA encoder, RTX Video and Linux Vulkan optimizations.** Windows NVENC and RTX Video avoid spurious D3D11 demotions during D3D12 readback growth, trim lock-busy wait latency, gate capability and API fields cleanly, cancel open GPU timestamp queries on error and pool render-target views weakly. On Linux, NVENC enables low-delay keyframe scaling and spatial adaptive quantization, and Vulkan buffer conversion reuses shared luminance samples to cut HDR tone-mapping shader work by about 23% in measurements. The Windows encoder and 10-bit 4:4:4 paths were tested and optimized on Google Cloud Compute Engine (datacenter L4) and the Linux encoder and Vulkan paths on Google Colab (datacenter T4), rather than consumer cards.
- **Optional: Frame Warp separate compute analysis.** Set `frame_warp_separate_analysis = true` in the configuration file (off by default, outside the console) to analyze Frame Warp motion on a separate compute queue apart from color conversion, falling back automatically if unsupported.
- **Faster packet pacing and delay-based bitrate.** With fixed packet pacing, larger pictures finish sending sooner to clients with small receive buffers. **Auto · Favor low delay** handles brief Wi-Fi pauses without cutting quality as aggressively (remains off by default).
- **Faster startup and capture recovery.** Fixed a rare startup hang that left sound playing with a blank screen, and you can stop a stream sooner while it’s starting. Capture recovers sooner after a graphics reset, a busy encoder retries with the same picture, and a window stream stops when its window closes instead of showing another application.
- **Multi-monitor and display restore reliability.** Physical displays keep the first stream’s mode when other screens turn off. Rubylight restores display settings after Windows refuses a change to HDR, scaling or rotation, keeps the restore record when a display listing is incomplete, and remembers your originals if the next stream fails to start.
- **Custom Windows scaling on virtual displays.** If Windows uses a custom scale such as 110%, a virtual display can start at that scale. Rubylight explains how to turn on separate scaling for each display.
- **Voice and audio headroom.** Guest voice chat recovers after a brief network dropout, and automatic bitrate accounts for the full cost of high-resolution PCM audio.
- **Linux Gamescope, GPU priority and encoder fixes.** A game runs only once when Rubylight switches to the system Gamescope at startup, ending a stream no longer hangs if the graphics driver stops responding, and the PC gets its sound back even if the sound server restarted between streams. On older graphics cards, motion no longer smears after a long stretch with little movement. On Linux systems with x264 164, moving parts of a software H.264 picture no longer freeze for a frame (at a small CPU cost). The Linux system package gives PyroWave encoding GPU priority by default when its helper is available, keeping streams smoother under heavy GPU load at the cost of fewer game frames (`RUBYLIGHT_GPU_PRIORITY=normal` turns it off).

#### Games and controls

- **Sync now** picks up new and reinstalled Steam and Epic games before Playnite refreshes its library. With **Remove uninstalled games** on, it clears stale Steam, Epic and Playnite entries but keeps games that are running, still installing or on a disconnected drive. Steam and Epic games you remove stay hidden. Switching between Playnite and the store keeps your edited covers and titles.
- **Quit game** can close the Playnite game you started from its tile.
- A back grip can press several buttons and triggers together. **Stick touch from movement** sets how far a stick moves before it counts as touched. The default is 10%, and 0 turns simulated touch off. Set either option for one game or all games.
- A controller shared over USB could fail to connect if it reported its model late.
- Touchpad gestures survive bursts of input, and the mouse wheel stays steady after a resolution change. A guest who switches to View only and back keeps the selected controller type.
- **Disconnect** and **End** work on the first screen while the second is open. If you switch Windows accounts, a returning second screen reconnects to its original account.

#### Setup, console and Work

- Windows setup rechecks a running host after a missed reply and remembers if it already reported an active game or stream.
- On Linux, the console hides game list limits for sources it can’t sync.
- Shared folder settings show which folders are missing or unreadable and which paths are now files. Choose **Refresh** to check again.
- If the console loses your PC during a restart or a settings restore, **Check again** looks for it without repeating the restart or restore.
- If a settings restore fails, open **Details** for file errors. If Rubylight also can’t undo the changes, it shows where to find the backup it made before restoring.
- **Workstation** game and device settings warn when changing speakers can end a background game. Save before starting or stopping another stream. Workstation supports one device and one controller at a time, with Work closed.
- If Windows refuses a Work sign-in with status 2055, the host log includes the extra reason when available.
- In Work, a failed clipboard or file transfer stays visible and tells you what to do next. If the browser blocks the clipboard, you can still edit your draft, select received text or save a picture.
- If shared folders change in Work, refresh the list and choose the destination again before uploading. If the picture stays live but controls stop responding, reconnect to Work.

<details><summary>Under the hood</summary>

PyroWave reuses image views on Windows and reserves about 6.5 MiB more memory at 4K for 4:2:0 video and about 13 MiB for 4:4:4 to handle fine noise. On Linux, a stalled upload now produces an error instead of waiting indefinitely.

While the NVIDIA driver prepares a 10-bit 4:4:4 picture for the encoder, the host now holds the graphics context’s lock to guard against a graphics-context fault during the handoff.

</details>

## New in 8.1.6

**Move a game to another screen or pause it while you play something else.** You can also listen to your PC without streaming video and give a Linux handheld its own Gamescope display and Steam login.

#### What's new

- **Pick up where you left off.** Home shows which device is playing. Choose **Continue here** in a supported browser to move the game. With **Pause games** (Quick Suspend) on, leave the first stream and choose **Pause and play** when starting another game. Both games use memory, so the option only appears when the PC is idle, has enough room and lets you pause the first game. Close the second game and choose **Resume game** to return. If the second game fails to start, Rubylight restores the first one.
- **Speakers only.** Turn on audio streaming, choose **System audio** on the PC and select **Speakers only** in Nightjar’s PC menu. You can listen without starting a game or sending video, controls or microphone audio. The device needs permission to view streams and launch apps.
- **Private Linux games.** Turn on **Run games in a private Gamescope display** under **Settings → Games** for the whole library, including new imports and Steam Big Picture, or just for one device. Choose **Always** or **Never** for individual games. Desktop still shows the real desktop. The [optional boot service](https://github.com/RamazanKara/Rubylight/blob/v8.1.6/docs/linux-install.md) lets you play private games with a keyboard and mouse before anyone signs in. Controllers require a local sign-in. Signing in leaves the game running. Once the game and its streams end, Rubylight restarts and picks up that user’s desktop.
- **Play two Steam games at once on Linux.** With native Steam, Bubblewrap and `dbus-run-session`, set **Steam profile for Gamescope** on a device or game. Open Steam Big Picture to sign in. Each profile keeps its own login, downloads and saves. Anyone who can launch that profile can use its saved login. Controllers can reach both games.
- **Store apps in Work.** On Windows 11 24H2 and newer, choose supported desktop apps by name under **Work → Approved applications**. Approval follows the signed app through updates. If another copy may be using the same data, Work asks before opening a second copy. Confirmation applies only to that pairing and app version. Work explains why an app can’t open. Some apps, including Paint, may show a window but refuse keyboard or mouse input.
- **Background games.** Work can find a standalone game’s program in a Steam or Playnite entry. It must run without a launcher, extra arguments or anti-cheat. Background play takes controller input only. For Playnite, update the connector, fully exit and reopen Playnite, then sync the library again.

#### Playing and switching games

- **Pause** and **Resume** are now in the Couch menu when the PC allows them. In Moonlight, hold **L3+R3** or press **Ctrl+Alt+Backspace** to open it.
- **Leave** normally keeps the game running. With **Quit game when everyone leaves** enabled, the last disconnection can close the game and lose unsaved progress. Save before leaving. **Leave and restore PC** also releases the stream’s display and restores sound when no other stream needs it. **Quit game** closes the game. Rubylight checks that a quit or restore request still belongs to the game you selected, even if another game started while you were confirming.
- To share a TV on Windows, edit a supported game and choose **Play together → Set up split screen**. You need the [co-op helper set up](https://github.com/RamazanKara/Rubylight/blob/v8.1.6/docs/nucleus-coop.md#split-screen-on-one-device) with that game added. Review and save the separate entry. It opens the helper as administrator with the game selected and uses Xbox One controllers. Assign the controllers and choose a layout in the helper. Your original entry stays as it was.
- For one Steam account on Linux, **Close idle Steam before a Gamescope game** is off by default. Turn it on to ask desktop Steam to exit after the PC has been idle for five minutes. Rubylight waits up to 30 seconds and never forces Steam to quit. Steam stays open if a game or download is running or Rubylight can’t tell.

#### Using the console

- **Game pages** show artwork, clips and when you last played. If the store has no playtime, you can see recent streaming time, with overlapping streams counted once. After a game, share a new clip from Home or download it if your browser can’t share files.
- **Quick settings** groups picture, sound, smoothness and controls. Find codec, capture and encoder choices under **Expert**. In **Key remapping**, choose the keys by name. Press **Ctrl+K** (⌘K on Mac) to search the console from any page.
- **Auto bitrate** in the browser can use recent measurements from the same connection to pick a starting rate. With automatic bitrate and stream tips on, opening Home after a stream can also lower the limit for a device that struggled. This can smooth out motion at the cost of fine detail. Choose **Undo** to restore the previous limit. Home asks before changing a fixed rate or limit.
- **Pairing** shows a waiting request or a QR code. The first paired device can approve others by default if it uses a certificate and has more than **Watch only** access. If a browser paired first, use **Devices → Approve new devices** to grant that permission separately from **Host control**.
- **Work** shows connections as they change. Choose **View**, **Control**, **Full access** or **Custom** for each device. If a browser loses its connection, it now explains when the PC hasn’t confirmed a request to end or restart the private desktop.
- **Sign-in.** When setting up the PC, keep the suggested username or enter your own. **Forgot password?** explains how to reset your password on the PC with Windows administrator approval. A reset signs out browsers and revokes API tokens. Paired devices stay paired.

#### Fixes

**Picture and sound**

- Starting a stream at a different resolution from the physical display could add a quarter of a second. Rubylight now skips that wait when no preparation command ran and the display answered. In our measurements, the median time until the decoder accepted the first picture fell from 328 ms to 75 ms in that case.
- Devices with a small receive buffer could lose parts of a large picture when **Packet pacing** was set manually. Rubylight now asks for smaller recovery pictures in H.264, HEVC and AV1. Pictures that fit still use your chosen rate. Large or closely spaced pictures may take longer to send.
- Timing exports could place capture and encoding too early on the host timeline. They now include the wait for the display to deliver each picture. Home shows network round trip separately from the time the PC takes to process a frame.
- A menu or background repaint could throw off the timing of the next game pictures. Rubylight now keeps the timing it learned while you played. On a fixed-refresh display, an early picture could also delay the next one by a full frame. The next picture now keeps its scheduled time.
- Some older NVIDIA cards on Linux could lose both H.264 and HEVC. If the encoder refuses an explicit reference frame count, Rubylight now lets it choose the count and tries again with the same codec.
- Task Manager could show high 3D activity on a nearly still desktop with NVIDIA hardware scheduling. Rubylight checks the GPU sooner after a picture. The effect on power use is unknown.

**Library, input and settings**

- [Work could fail to open on Linux](https://github.com/RamazanKara/Rubylight/issues/407) when the processor had to draw the desktop. The private display now uses Mesa when available so it can start without access to the graphics card.
- In Italian and other languages, **RTSS sync mode** could show a saved choice as custom or fail to save a new one. The menu now translates only the labels.
- A quit request from Moonlight could appear to succeed while another game was starting. Rubylight now reports a conflict when the game changes before it can act.
- A local Playnite game could stay open after **Quit game**, especially if you chose a different Play action or the game had no install folder. The connector now reports the selected game file on launch and reconnect. Rubylight follows its child processes and resets tracking on a quick relaunch. If it can’t identify the file, it leaves other games in the same folder alone.
- **Quit game** could leave a game running after its launcher exited. Rubylight now recognizes more saved Steam entries and follows directly imported Windows games even when the install folder is missing. It also honors a shutdown timeout saved as text, including zero.
- Steam and Epic games could remain in the library after uninstalling them with Playnite enabled. Turn on **Settings → Games → Library sync → Remove uninstalled games** and choose **Sync now** on the Games page. A complete sync also removes deleted Playnite games. Partial lists and renamed entries are protected.
- After you fixed a typo in `apps.json`, the console could still reject a save if the file size and timestamp stayed the same. Saving now checks the file again and preserves unreadable edits.
- A missing pointer can now reappear even when the mouse hasn’t moved. Rubylight retries a cursor image that didn’t fit in the outgoing queue.
- Quick swipes could make the pointer jump in Steam Input’s trackball mode. The virtual Steam Controller now sends reports on a 4 ms timer. A button or touch change normally waits for the next tick. Several changes at once can take longer because each goes out on a separate tick. On Windows, install the updated gamepad driver.
- A keyboard or mouse could stop responding after a driver update. Rubylight checks again if Windows adds devices while it reads the list.
- The graphics card menu now groups repeated entries for the same device and still distinguishes separate cards with the same name. When Windows can’t tell them apart, use **Automatic**. The support bundle shows repeated entries without listing the cards’ device IDs.

#### Frame rate and encoding

- **Windows.** With Direct Driver Push and the optional RTSS setting `frame_limiter_queue_clamp`, Rubylight can now leave the GPU time to finish drawing even when the game is close to the requested rate. Sustained delays at high load can temporarily lower a 60 fps limit to 58.2 fps. This trades a few frames per second for shorter waits. The setting stays off by default.

**Linux software encoding**

- **AV1** now defaults to speed 9. With eight encoder threads, larger pictures can encode faster during motion. The first picture can take longer and use more data, and fine edges can look softer. Choose **Settings → Picture → Preset → Lowest latency** for speed 10.
- **HEVC** with **Balanced** now gives the encoder two frames’ worth of bits to stay closer to the requested bitrate during motion. Some keyframes can be larger and fine patterns can lose detail. Choose **Lowest latency** for the previous one-frame buffer.

#### Known limitations

Under deliberate GPU stress, a 1080p HEVC stream set to 120 fps averaged 110.4 fps. One isolated repeat with the same signed build averaged 119.7 fps. The cause is unknown. We have no comparison with 8.1.5 for this workload.

In one display self-test, switching the virtual display back on shifted the second monitor horizontally by 1,280 pixels. Both monitors kept their resolutions and refresh rates. The layout restore reported no errors.

<details><summary>Under the hood</summary>

On encrypted connections with Nightjar 8.1.6, Rubylight can send video, audio and control setup details in one reply. Older clients can still request each separately. PyroWave sends small pictures sooner on known wired links.

The [native API](https://github.com/RamazanKara/Rubylight/blob/v8.1.6/docs/native-api.md) adds `session.targeted_quit` and `session.targeted_end`. A game returning from the background gets a new target, so an earlier confirmation expires. The console’s app list API also includes last played and playtime when the local store supplies them.

Rubylight spends less CPU time resizing video on Linux and packing most PyroWave frames. In our measurements, resizing took 20.6% less time. Packing 4K 4:4:4 frames took 10.5% less time, while wide 1080p records took 2.5% longer. These figures describe individual processing steps. Linux software encoders also reuse input frames and refresh HDR metadata when it changes.

Rubylight splits recovery calculations for large pictures across workers and skips recovery layouts that exceed a PyroWave frame’s packet budget.

On Windows, AMF and PyroWave now reuse the output list for each batch of pictures. Quick Sync counts padding once for both bitrate reporting and stall detection. The stream still carries the same bytes.

D3D12 virtual displays skip redundant waits when a copy has already finished. The driver samples fast copies and times every copy when the GPU falls behind. Color conversion uses half as much shared memory for chroma in the 4:2:0 and encoder focus shaders. The optional RTSS limit can still respond when AMD briefly stops reporting load.

Timing reports can trace a gap between consecutive pictures from host capture through Nightjar playback. They compare intervals on each system’s own clock and flag gaps that the receiver had already smoothed out. Capture timing collection skips the sample buffer when logging is off.

**Building and testing.** The developer tools can suggest a first test from a topic, keep results when a check is interrupted and match Windows results to checks skipped on Linux. The CI report distinguishes a successful poll from a complete set of passing jobs.

</details>

[Compare all Rubylight changes since 8.1.5](https://github.com/RamazanKara/Rubylight/compare/v8.1.5...v8.1.6)

#### Thank you!

Welcome to our new contributors NickMagic25, Jonathan LoBue and freender!

- You can now [remap buttons and back paddles for a single PC or game](https://github.com/RamazanKara/Rubylight/issues/401). Thanks to **NickMagic25** (@NickMagic25, [#388](https://github.com/RamazanKara/Rubylight/pull/388)).
- Apple TV can play HDR10 streams, and [HDR calibration responds to the remote and controller](https://github.com/RamazanKara/nightjar/issues/473). Thanks to **NickMagic25** (@NickMagic25, [#400](https://github.com/RamazanKara/Rubylight/pull/400)).
- The virtual Steam Controller now sends reports on a [4 ms timer](https://github.com/RamazanKara/Rubylight/pull/391). Nightjar keeps the [gyro available](https://github.com/RamazanKara/Rubylight/pull/389), recognizes a [wired controller on Linux](https://github.com/RamazanKara/Rubylight/pull/392) and picks up input again after wake. Thanks to **Jonathan LoBue** (@jlobue10, [#393](https://github.com/RamazanKara/Rubylight/pull/393)).
- While browsing games on TV, [the selected row](https://github.com/RamazanKara/Rubylight/pull/390) stays in view, [the top bar](https://github.com/RamazanKara/Rubylight/pull/399) scrolls away and [the focus ring](https://github.com/RamazanKara/Rubylight/pull/396) stays clear of other covers. [Apple TV scrolling](https://github.com/RamazanKara/Rubylight/pull/395) follows the screen refresh rate. Back takes you to the top. Thanks to **freender** (@freender, [#398](https://github.com/RamazanKara/Rubylight/pull/398)).
- Nightjar can list just the settings you changed. Thanks to **Jason** (@jtsorlinis, [#384](https://github.com/RamazanKara/Rubylight/pull/384)).
- **@IQSANS** asked to [use a phone as PC speakers](https://github.com/RamazanKara/Rubylight/issues/377). **@c7r4x** compared [two starts with a 5.1 receiver](https://github.com/RamazanKara/Rubylight/issues/394).
- **@VirtualGIT20** showed us [where focus was hard to see on Android TV](https://github.com/RamazanKara/nightjar/issues/445). **@ZeroFox5866** asked to [play from two PCs on one TV](https://github.com/RamazanKara/nightjar/issues/465).
- **@GBry** described [losing a stream when switching apps](https://github.com/RamazanKara/nightjar/issues/460). **@sakthyvelsivanesan-code** asked to [send gestures from a built-in Mac trackpad](https://github.com/RamazanKara/nightjar/issues/458).
- **@ObsoleteSavior** identified the [built-in Steam Machine receiver that Nightjar missed](https://github.com/RamazanKara/nightjar/issues/471).
- **@ludipraxa** described [playing together on one TV](https://github.com/RamazanKara/Rubylight/issues/405), found [which virtual controllers appeared in setup](https://github.com/RamazanKara/Rubylight/issues/406) and asked to [keep the USB receiver on that device for one game](https://github.com/RamazanKara/nightjar/issues/478).
- **@thomassicaud** isolated [a startup crash in Work on Linux](https://github.com/RamazanKara/Rubylight/issues/407) and found how to keep the private desktop running.
- **@Kirihi147** tracked down [crackling on Windows](https://github.com/RamazanKara/nightjar/issues/475) by comparing audio settings. **@davidigea** traced [two misplaced keys on Spanish keyboards](https://github.com/RamazanKara/nightjar/issues/476) to their physical positions.
- **@Senescento** reported [missing trigger travel and rumble on an 8BitDo Pro 3 and getting stuck in Controller test](https://github.com/RamazanKara/nightjar/issues/446).
- **@Nicodark284** shared [two logs from an LG TV](https://github.com/RamazanKara/nightjar/issues/472) showing where video froze while sound kept playing.
- **@malcommoniz** shared [session reports](https://github.com/RamazanKara/nightjar/issues/456) that helped us trace gaps between pictures.
- **@VirtualGIT20** shared [frame timing reports](https://github.com/RamazanKara/Rubylight/issues/144) and [recordings after reconnecting](https://github.com/RamazanKara/nightjar/issues/7). **@what9000**, **@c7r4x** and **@Dur-K** compared [pacing in games](https://github.com/RamazanKara/Rubylight/issues/291). **@Dur-K** also asked for [small receiver buffers to stay protected at a fixed rate](https://github.com/RamazanKara/Rubylight/issues/339).
- **@Felitendo** described how [Gamescope defaults](https://github.com/RamazanKara/Rubylight/issues/373), [two Steam accounts](https://github.com/RamazanKara/Rubylight/issues/374), [play before sign-in](https://github.com/RamazanKara/Rubylight/issues/378) and [closing idle Steam](https://github.com/RamazanKara/Rubylight/issues/380) would help at home.
- **@galaxychickendog-git** tried [background games from a launcher](https://github.com/RamazanKara/Rubylight/issues/335), **@pissssman** traced [Work startup failures to Store apps](https://github.com/RamazanKara/Rubylight/issues/341) and **@razz2234** reported [games left behind after uninstalling](https://github.com/RamazanKara/Rubylight/issues/387).
- **@KashifRehmanPK** investigated [flicker and idle GPU activity](https://github.com/RamazanKara/Rubylight/issues/315), **@jun182** reported [missing Linux video encoders](https://github.com/RamazanKara/Rubylight/issues/386) and **@luchoarielramirez** spotted [a graphics card listed twice](https://github.com/RamazanKara/Rubylight/issues/383).
- **@samiur** reported [lost keyboard input after upgrades](https://github.com/RamazanKara/Rubylight/issues/269). **@J32US** and **@shikkoku** helped track down [missing mouse pointers](https://github.com/RamazanKara/Rubylight/issues/222).

## New in 8.1.5

**You can now set Work to 4K at 120 fps on Windows and Linux.** You can sharpen a game in the browser, and Steam games that started with a black screen in Gamescope now show up.

#### Thank you!

- **@luchoarielramirez** reported that [H.264 was missing on older Radeon cards and Remote Input couldn’t connect](https://github.com/RamazanKara/Rubylight/issues/383).
- **@Felitendo** asked for a sharper, smoother [Linux desktop in Work](https://github.com/RamazanKara/Rubylight/issues/305#issuecomment-8076340362), tracked down why [Steam games stayed black](https://github.com/RamazanKara/Rubylight/issues/375) and measured how much quieter [stereo games](https://github.com/RamazanKara/Rubylight/issues/379) sounded.
- Nightjar gains [split screen search](https://github.com/RamazanKara/Rubylight/pull/369) from **@karsyboy** and a [Mac mouse setting](https://github.com/RamazanKara/Rubylight/pull/371) from **@lennybakkalian**. On Windows, it avoids a green flash and [can start streams sooner](https://github.com/RamazanKara/Rubylight/pull/376). Thanks to **Don** (@donny110, [Rubylight #372](https://github.com/RamazanKara/Rubylight/pull/372)). Welcome, Don!

#### What's new

- **Choose the size and speed of Work.** Open **Workstations → Setup** and pick a resolution from 720p to 4K and a frame rate of 30, 60 or 120 fps. The frame rate you get depends on your PC. With **Match device** and Nightjar 8.1.5, Work follows your screen size when the open windows fit.
- **Smoother, sharper windows on Linux.** Work can now draw the desktop and encode the stream on the graphics card, leaving more of the processor free for your apps. If the card can’t do both jobs, the processor takes over where needed. Rubylight’s start page tells you why.
- **Sharper picture in the browser.** When a game fills a screen larger than the stream, turn on **Sharper picture** in the stream menu to bring out fine detail. Guests have the switch in their bar too. It’s off by default and appears in browsers with WebGPU support.
- **Send Ctrl+Alt+Del to Windows.** If the sign-in screen asks for it, open **Keys** in the browser’s stream menu or choose **Security screen** in Nightjar. The PC needs Rubylight’s input driver.

#### Different after updating

**Work starts at 1080p and 60 fps**, including on existing setups. Text is sharper and scrolling looks smoother, at the cost of more bandwidth and more work for the PC. If it can’t keep up, Work sends fewer pictures at the same size. You can still choose the old 720p at 30 fps.

#### Fixes

**Less work for the PC**

- While a stream has no sound device to read, Rubylight looks for one 100 times a second instead of 500.
- On Linux, Rubylight sleeps until a game opens its first window. Before, it looked for a picture a thousand times a second.

**Picture and smoothness**

- **H.264 on older Radeon cards.** Some drivers refused to turn adaptive quantization off or to use the default speed preset. Rubylight now keeps the driver’s setting in those cases. This also applies to HEVC and AV1. A quality preset you choose yourself still has to work, as does adaptive quantization if you turn it on.
- **Remote Input** now connects even when the graphics card can’t encode the requested video format. Rubylight sends a stored black frame to clients that need one.
- If a new resolution or frame rate leaves the picture frozen, Rubylight goes back to the last one that worked. With **Max encode resolution**, the smaller picture now counts when choosing a frame rate.
- Reconnecting to a still desktop now shows the latest picture. A second fullscreen game can recover even if the first one couldn’t switch capture methods.
- On Windows, your monitors keep their refresh rates when a stream ends, even if you extended the desktop for the stream.
- Starting or ending a stream with a fullscreen SDR game open leaves Windows HDR on if you had it on. Rotated monitors get their resolution back, and the privacy curtain follows changes to the screen layout.

**Sound**

- Stereo games could play up to 10 dB too quietly on a stereo device when the PC used surround. They now play at their own level. A private Gamescope session keeps the first device’s speaker layout, up to 7.1, until you restart the game.
- On Linux, sound meant for the rear speakers no longer comes from the center speaker and subwoofer. If your chosen output disappears, the stream goes quiet until it returns.
- Sound falls behind less when the PC’s network connection is busy.

**Controllers, co-op and games**

- Games find more controllers connected over USB/IP. Two fingers on a DualShock 4 touchpad now register separately.
- Taking back control from a guest no longer leaves the mouse button down. Joining a game won’t replay old vibrations.
- Guests get the permissions on their invite unless you change them. A device you pair later stays paired when the invite expires. Older versions of Nightjar can use invites outside your home network again.
- **Quit game** leaves another person’s copy of the game alone. It also leaves a new game running if the one you confirmed has already ended.
- Large ROM folders and a partial Battle.net scan no longer make installed games disappear.

**Work and browser play**

- If Work won’t reopen after its Linux desktop crashes, choose **Retry cleanup** in the console. It clears what’s left of the old desktop so you can start a new one.
- Clearing the clipboard in Work no longer blocks the next paste. Copying the same text again on the PC keeps an earlier file transfer from replacing it.
- A window that hasn’t changed appears when you join. On Windows, you can type and move the mouse between pictures, and background games respond sooner after a still scene.
- Files dropped on the Work clipboard in the browser are ready to paste. Shared folders with links at the top no longer look empty. On Linux, copying from a slow app keeps video and sound moving.
- Blocking site data no longer leaves Play at “Connecting”. Lifting a second finger in Work no longer drops what you’re dragging with the first.

**Linux**

- Steam games and Steam’s questions now appear in a private Gamescope display. A slow start can still show black until the first window opens.
- Thin lines and colors survive better when streaming at a smaller size. Games opened before Rubylight now pick up the Vulkan frame limit.
- Touch and pen land in the right place in a single window. Typing follows the PC’s keyboard layout when the desktop reports it.
- A slow sign-in check no longer closes your Work apps. SteamOS can go back to the previous version even with automatic startup off.

**Console, setup and connecting**

- If Rubylight crashes while changing a Radeon frame limit on Windows, it restores your old limit on restart.
- Two tabs editing the same game no longer overwrite each other’s changes. If someone deletes the game during a conflict check, your draft stays open. Save again to add it back.
- Undo during a save counts, and changing a game setting replaces the old imported value.
- Recordings stop at the storage limit and keep the completed part. Deleted clips disappear from older pages too.
- You can sign in using more router and VPN names and play over IPv6 at home. Internet Play tells you when the clocks disagree.
- Setup backs up the old display and controller drivers before replacing them. Quiet updates wait while co-op players can reconnect. The console tells you if Windows needs a restart.

<details><summary>Under the hood</summary>

- Linux Work needs Xwayland 23.1 or later to draw on the graphics card. Windows keeps a drawing interval you set after an interrupted Work session.
- The WebGPU option uses FSR 1 to enlarge and sharpen the picture. The original video takes over if processing falls behind.
- After an AMD encoder skips a picture, playback resumes at a keyframe. A stalled NVIDIA encoder can no longer block a reconnect indefinitely.
- The stream reports the bitrate the encoder accepted. Statistics leave out pictures that never went out.
- Support bundles hide excluded titles, game and shared folder lists, emulator profiles and custom STUN servers.

</details>

<details><summary>All fixes</summary>

All 129 fixes since 8.1.4, each with its change in the source code.

**Picture, encoding and displays**

- What somebody set themselves is not put back ([25ec3501](https://github.com/RamazanKara/Rubylight/commit/25ec3501ac51b57ab70b76f0591a6958682f17b0))
- Keep the stream refresh and protect other owners on GPU changes ([e23bf540](https://github.com/RamazanKara/Rubylight/commit/e23bf540e57c5795f1a3e2cb85d954117f5e6403))
- Report the applied bitrate and use coded dimensions for rate limits ([df5a3f57](https://github.com/RamazanKara/Rubylight/commit/df5a3f572117cb9cce15df321431cde9251b830b))
- Stop dependent pictures after gaps and avoid orphan output threads ([a03d681f](https://github.com/RamazanKara/Rubylight/commit/a03d681f52894c05271b183e129823197fabb7d6))
- Bound output worker shutdown before device loss is reported ([edf47e10](https://github.com/RamazanKara/Rubylight/commit/edf47e10d8324ba73f262dc63e261c8e3dae39f4))
- Refresh repeated pictures when HDR peak brightness changes ([204115ae](https://github.com/RamazanKara/Rubylight/commit/204115aea1c7dbde43e53d053beed8a9cc70d756))
- Keep the previous mode until the encoder returns a keyframe ([9296af92](https://github.com/RamazanKara/Rubylight/commit/9296af92156bb53303f47b274c141fe4c3a15f3f))
- Rearm fullscreen recovery and reserve time for first-picture fallback ([ec774f9f](https://github.com/RamazanKara/Rubylight/commit/ec774f9f6b1f58fe89156b1d5a6111c2d17d98af))
- Leave the latest surface queued while the D3D12 copier is full ([8546998b](https://github.com/RamazanKara/Rubylight/commit/8546998b604bc80b8c612e4e26bc06441673d434))
- Restore interrupted driver changes and preserve local profile edits ([88a33e05](https://github.com/RamazanKara/Rubylight/commit/88a33e05858cca9f959e30373c789189187efc74))
- Limit HDR offers to the codecs enabled for the device ([ed843222](https://github.com/RamazanKara/Rubylight/commit/ed8432220f5ef982fcfbb30a6a5dbced46e40da5))
- Report source timing against the display refresh at stream end ([1fedadff](https://github.com/RamazanKara/Rubylight/commit/1fedadfff86b81c15a18ac9f2af79f1716b52074))
- Keep H.264 when the driver refuses to turn VBAQ off ([a3169536](https://github.com/RamazanKara/Rubylight/commit/a3169536f0ae24e29f2ad7296a0c9c6e09d2f857))
- Let the driver keep its preset when it refuses the default speed ([4777699b](https://github.com/RamazanKara/Rubylight/commit/4777699b166bb213e63f00bd855c82f35f6f1c58))
- Real monitors keep their refresh rate when a stream ends ([79ee3d6c](https://github.com/RamazanKara/Rubylight/commit/79ee3d6c9d749a0d7e1c6826db9758a7daa77ba4))

**Sound**

- Poll less often while the stream has no device to read ([9f7ae3ad](https://github.com/RamazanKara/Rubylight/commit/9f7ae3ad128e077f735f5b9aed2f4f07ca85082d))
- Stereo games keep their level on a surround output ([6b2810b1](https://github.com/RamazanKara/Rubylight/commit/6b2810b1d6318478636904800f8de189d8740bc5))
- A private game's layout is told right, and loud games are not clipped ([59a08769](https://github.com/RamazanKara/Rubylight/commit/59a0876936b59f96dd937c0f8cb5311b2c90767c))
- Only promise the layout a private game can start with ([a7dce9e3](https://github.com/RamazanKara/Rubylight/commit/a7dce9e3796c2def095535d636565af4f4688539))

**Controllers, mouse and keyboard**

- No mouse button stays down after a guest loses the mouse ([43fedbfe](https://github.com/RamazanKara/Rubylight/commit/43fedbfe0121193d4be53dc6b8102260c7c2fbf2))
- A refused press does not swallow the releases behind it ([48a74e63](https://github.com/RamazanKara/Rubylight/commit/48a74e63f3e6abdff721bc0da7cab4684dc1f9e1))
- Give simultaneous ViGEm DS4 contacts distinct tracking numbers ([f0e1a327](https://github.com/RamazanKara/Rubylight/commit/f0e1a3271d179a3c11cfc0e246a62a1f2b00791b))
- Wait for forced USB controllers at game launch ([81479c80](https://github.com/RamazanKara/Rubylight/commit/81479c80b5173f99792bf4984a1c15d8764094cf))
- Leave earlier rumble behind when taking a seat ([c008b885](https://github.com/RamazanKara/Rubylight/commit/c008b88513d939d820efca56cda264dd08d09cae))
- Let Remote Input connect without a live video encoder ([485bca41](https://github.com/RamazanKara/Rubylight/commit/485bca41b6e264a895fe96d4967447103cbd717d))

**Games and library**

- A save never undoes an edit it has not seen ([fba0eed6](https://github.com/RamazanKara/Rubylight/commit/fba0eed6b6089d438664ae95a6107675bc899d64))
- Distinguish inaccessible library metadata from a missing file ([38f51562](https://github.com/RamazanKara/Rubylight/commit/38f51562ec7f1dd4fc761439e0eec5944baf933c))
- Revalidate older loaded pages on refresh ([81c4ba06](https://github.com/RamazanKara/Rubylight/commit/81c4ba0675121196c5c58cf6b10d8ef86d0ab10a))
- Load the focused and nearby covers first ([470a6e7a](https://github.com/RamazanKara/Rubylight/commit/470a6e7aee4fcad65ee2dbe3c7c54c0038b5e09a))
- Keep co-op games open during reconnect grace ([e5854ea4](https://github.com/RamazanKara/Rubylight/commit/e5854ea486f9aaa82cd6ef97d7dfa0f51087c16c))
- Keep games after partial reads and refresh temporary covers ([302426e6](https://github.com/RamazanKara/Rubylight/commit/302426e663111916460dbdbdb369cda01aae135a))
- Defer desktop state commands until sign-in ([449c1933](https://github.com/RamazanKara/Rubylight/commit/449c1933ee6150b046d792d3c502990bcdf9c334))
- Restrict launcher tracking to the player and refresh on quit ([71f8a1d0](https://github.com/RamazanKara/Rubylight/commit/71f8a1d0db86746342f293f84f6facc2fb96c7be))
- Discard refused buffers and announce when recording is disabled ([472fa74d](https://github.com/RamazanKara/Rubylight/commit/472fa74d8f1c776411f0fb493a8e06626be8c4f5))

**Work and clipboard**

- Files dropped on the clipboard in the browser are on the clipboard ([39c14ed5](https://github.com/RamazanKara/Rubylight/commit/39c14ed5adc8d3c6d55d57e52cfc9c8088faa1b7))
- A folder is not called empty while more pages follow ([0dce938e](https://github.com/RamazanKara/Rubylight/commit/0dce938e8a2fff6cb1fd1d2ce5f0b3f607a2cfab))
- Bound the file selection retained for a clipboard drop ([7656bfc1](https://github.com/RamazanKara/Rubylight/commit/7656bfc17e1deb9276d7d9459ce2eb9f7ab7b466))
- Keep the newest copy and distinguish updated files ([77114f3f](https://github.com/RamazanKara/Rubylight/commit/77114f3f2dc4638a351b15a146298ef0c282b704))
- Wake idle capture for a browser waiting for a picture ([a0b74b6e](https://github.com/RamazanKara/Rubylight/commit/a0b74b6e9e36f63e4381e6c828c617f09071ad53))
- Keep slow Linux clipboard owners off the media loop ([44baa45f](https://github.com/RamazanKara/Rubylight/commit/44baa45f45c252952ad1daf36aa992374fea8ee5))
- Hear a new picture after an empty idle capture ([8c874ca2](https://github.com/RamazanKara/Rubylight/commit/8c874ca2061ce901e572ad129d7fc6b9d7f66e4a))
- Wait for outstanding game packets before polling another picture ([b5a842b7](https://github.com/RamazanKara/Rubylight/commit/b5a842b7377e987dec60f0bd5a62442f0c0e5e94))
- Keep Windows feeds ready for input between video deadlines ([d1746928](https://github.com/RamazanKara/Rubylight/commit/d174692841084a516dc3a967b53dadde04f89236))
- Files copied from OneDrive reach the device ([5fdfc95f](https://github.com/RamazanKara/Rubylight/commit/5fdfc95f44ae64534685b4375d1ed673588deeaf))
- Release pending browser requests when a window moves ([53dfa004](https://github.com/RamazanKara/Rubylight/commit/53dfa0049a58da64ad05b1ba07b179a1ed2aad84))
- Keep the paste destination when the clipboard is cleared ([2fda2487](https://github.com/RamazanKara/Rubylight/commit/2fda24871fb85e1c5222dc37913fc9318704a3ac))
- Keep newer clipboard copies ahead of file downloads ([2a6d794e](https://github.com/RamazanKara/Rubylight/commit/2a6d794ec1a67e0ded89c7d85577f48935e08792))
- Restore only the drawing interval set by this session ([de5a1591](https://github.com/RamazanKara/Rubylight/commit/de5a1591fdefe0c50f623739060b94aa11b826b4))

**Browser players and guests**

- Ctrl+Alt+Del is not offered where it logs out ([a7a3aac9](https://github.com/RamazanKara/Rubylight/commit/a7a3aac9883f201b7f6255459e2019753c49e119))
- The sharper picture tells a slow card from a hitch ([9b5078c6](https://github.com/RamazanKara/Rubylight/commit/9b5078c6757f13ba7ede9afc075abfd3f27ec96f))
- A picture left to the browser costs the card nothing ([b9e5bfa9](https://github.com/RamazanKara/Rubylight/commit/b9e5bfa94c65602eecec7ff0d2b7d95c7fb31f51))
- Late offers, old browsers, touchpad drags and an undo during a save ([4a496ae0](https://github.com/RamazanKara/Rubylight/commit/4a496ae0ac6078dab61783479094a7d41deedf7e))
- End a stalled diagnostic at the join deadline ([bd07a6f6](https://github.com/RamazanKara/Rubylight/commit/bd07a6f68cbb6a4542de941ce94053851003d3e8))
- Play and the console open in a browser that blocks site data ([b96bcd80](https://github.com/RamazanKara/Rubylight/commit/b96bcd80a83c2efaf433d0268a8d1a12a814e7aa))
- Apply console codec overrides to rooms and their picker ([fc5e7361](https://github.com/RamazanKara/Rubylight/commit/fc5e7361a71403604eb306dc0b8c3ad1af35deb4))
- Retry a recovery request refused during keyframe backoff ([63b4c4d9](https://github.com/RamazanKara/Rubylight/commit/63b4c4d9faecceb5542539351326599a7071d7d2))
- Keep listening for ICE after an answered check ([69d01da1](https://github.com/RamazanKara/Rubylight/commit/69d01da11106a2c2a35f1ed6b0717d969195f6d6))
- Open the console under the PC's router, tailnet and IPv6 names ([0afb6661](https://github.com/RamazanKara/Rubylight/commit/0afb6661e76c4ea2c00914ac8373c4e3f7524784))
- A friend gets the rights the invite promises ([1127d73c](https://github.com/RamazanKara/Rubylight/commit/1127d73c25f8db47ac920ee7f727edc707b4593b))

**Connection and pairing**

- An old picture after a reconnect, leftover Gamescope programs, late displays ([516a7f0a](https://github.com/RamazanKara/Rubylight/commit/516a7f0a164e0cc3552223def812549b00f393bd))
- Keep streaming when Linux rejects UDP segmentation ([f9c3407e](https://github.com/RamazanKara/Rubylight/commit/f9c3407e3c0bb9ad73d4db5d11fabc9a0ebf9802))
- Wake on client activity or shutdown ([88e5f962](https://github.com/RamazanKara/Rubylight/commit/88e5f96260fcfb22db8a5a4c2a50d8f55e2eb682))
- Wake reconnects when the last stream releases capture ([b9d9f979](https://github.com/RamazanKara/Rubylight/commit/b9d9f979d98cabd0aaf52c4a92a960d36973903b))
- Sound packets of one pass share one wait for a busy network card ([a9015ef3](https://github.com/RamazanKara/Rubylight/commit/a9015ef384d4a62c1240f3911b70f0eb70c47e84))
- Only pictures that left the PC count as sent ([c5feb860](https://github.com/RamazanKara/Rubylight/commit/c5feb860fbefadbc06d5486e94683ca98675b35a))
- Warn once when UDP segmentation keeps failing ([dbe65b8f](https://github.com/RamazanKara/Rubylight/commit/dbe65b8f5d67c24a4e517bf2d8d8664e4558b6dd))
- Use the WANIPConnection version the router advertised ([06b3af11](https://github.com/RamazanKara/Rubylight/commit/06b3af11c59817a93fc2da286a08ff68e320e4d5))
- An older Nightjar can use an invite from outside again ([d2b7cfe9](https://github.com/RamazanKara/Rubylight/commit/d2b7cfe937e7dda47c5bebd6f268bacedd2a09b2))
- A friend who pairs with a PIN later stays ([381970fc](https://github.com/RamazanKara/Rubylight/commit/381970fcbda3f72adf78bb97dd71f57ee1b4bd36))
- Say that the clocks differ when that stops play over the internet ([a516fb39](https://github.com/RamazanKara/Rubylight/commit/a516fb39831f603b86e02c3e15ace43231adec21))
- A start with a wrong clock keeps the console's certificate ([23e00dd5](https://github.com/RamazanKara/Rubylight/commit/23e00dd5473e553e6afe8426cb1d99ef08c5ba1d))
- Finish startup on the first delivered keyframe ([727df21f](https://github.com/RamazanKara/Rubylight/commit/727df21f105de39d7ef5b05786063b8b2ecf1fc8))

**Console**

- A translated console does not rename games ([4d75c890](https://github.com/RamazanKara/Rubylight/commit/4d75c890297a54b79c3b1acd3b1ec8df1c671d8b))
- Quit only the launch shown in the confirmation ([a94baab3](https://github.com/RamazanKara/Rubylight/commit/a94baab3e51936a755477ed407eff35f2c51321a))
- Fetch one device list and one power inventory per refresh ([4abcf680](https://github.com/RamazanKara/Rubylight/commit/4abcf6801c9d5e14d5c0294ec340ac6f4a54e33d))
- Hide dynamic HDR metadata on Linux ([f929326e](https://github.com/RamazanKara/Rubylight/commit/f929326e9cc2c0bde84a2deb2c3e5a00565971d0))
- Distinguish explicit stream choices from automatic defaults ([a13bbf47](https://github.com/RamazanKara/Rubylight/commit/a13bbf47dd11fd1bea42cec522284d6b7aa3fcca))
- Edit the game setting that actually wins at launch ([43a01a64](https://github.com/RamazanKara/Rubylight/commit/43a01a646e144c53297d456bf69e8dfa400b3a8c))
- Respect and clear legacy device phase lock ([36e8508c](https://github.com/RamazanKara/Rubylight/commit/36e8508c54a0e948915607c140b2c3212c134774))
- Show the host limit for display restore delay ([36559aac](https://github.com/RamazanKara/Rubylight/commit/36559aac0c500aaf1b831781bb2533fd06d4a834))
- Keep the confirmed backup choice through download ([f370eb5c](https://github.com/RamazanKara/Rubylight/commit/f370eb5cd57c124493ecaf5c23f672bb9a39e4a1))
- Keep webhook edits and secret labels with their receiver ([96e42c77](https://github.com/RamazanKara/Rubylight/commit/96e42c77b46e7325fc5e522fc2fec4040e01ad26))
- Preserve display selection while tabbing to Make primary ([4bce3149](https://github.com/RamazanKara/Rubylight/commit/4bce3149ea99bac562ac9ed75fa4a894290a1709))
- Check the game revision again after confirming a replacement ([9e2aa36e](https://github.com/RamazanKara/Rubylight/commit/9e2aa36e22189938dd789e42183a860b59bf2142))
- Fetch bursts of new clips in pages during refresh ([d1bd3fe0](https://github.com/RamazanKara/Rubylight/commit/d1bd3fe099f93e26180e14d9844b950d5f43e6ae))
- Translate the clipboard unavailable message ([b5e74992](https://github.com/RamazanKara/Rubylight/commit/b5e74992dbd436877ec706492208cbc31822165f))
- Respect the browser’s explicit Chinese script ([2ed5089d](https://github.com/RamazanKara/Rubylight/commit/2ed5089d18d28385571ce944d6425b1e949595b0))
- Complete the language tables and keep counts and names visible ([8b6a8512](https://github.com/RamazanKara/Rubylight/commit/8b6a8512df81b32873ee5050a325a00cef4f62d5))
- Explain which clients match the Work display automatically ([da04cda5](https://github.com/RamazanKara/Rubylight/commit/da04cda5c8ff39d95199be871b37adb305b04cdb))
- Keep a game draft when a conflict reload finds it deleted ([826b5f9d](https://github.com/RamazanKara/Rubylight/commit/826b5f9da83a81e29be06c9bff4926d26551c70d))

**Linux**

- Steam games show their picture in a private Gamescope display ([6ba04de0](https://github.com/RamazanKara/Rubylight/commit/6ba04de0ade5992a4e847be321e9f120058e2e84))
- Going back to the version before works on SteamOS in two more cases ([7cf8a29e](https://github.com/RamazanKara/Rubylight/commit/7cf8a29eb5e7dd35683dc0487829a797e037f6af))
- Reopen a missing codec before submitting memory frames ([6712fb38](https://github.com/RamazanKara/Rubylight/commit/6712fb38d647ebc3a1b0f1d9ce360c9064aaf283))
- Restore displays enabled only for a stream after a crash ([2a86d855](https://github.com/RamazanKara/Rubylight/commit/2a86d855bbb4f893053316ac589599db26ccbbdf))
- Keep unmarked children in the launch session ([122d3c30](https://github.com/RamazanKara/Rubylight/commit/122d3c30341e1ac0febad77bfd3a85cdca030b7f))
- Keep Quick Suspend recovery after inspection errors ([278bb7b9](https://github.com/RamazanKara/Rubylight/commit/278bb7b943af1ad5322299e8b7d06e1c684f8657))
- Verify a slow Work login reply again before allowing media ([9b6c21eb](https://github.com/RamazanKara/Rubylight/commit/9b6c21eb92b447a12456ef101cce36f155aa70f8))
- Release the wake inhibitor during explicit sleep requests ([b35a6fda](https://github.com/RamazanKara/Rubylight/commit/b35a6fda637f14bf8ad73004b8e65277dfb43a00))
- Map native touch and pen to the streamed window ([30cf1010](https://github.com/RamazanKara/Rubylight/commit/30cf10102778c720c484c6caab6cbdd2147b45d9))
- Type client text using the active desktop layout ([60dfc183](https://github.com/RamazanKara/Rubylight/commit/60dfc1832abf69f4c880bc2019c3057bdd9faf28))
- Cancel unanswered portal waits and retain validated grants ([b2eae4f6](https://github.com/RamazanKara/Rubylight/commit/b2eae4f614f353894f1897866d0d25660eb27bd0))
- Negotiate x264 reference recovery and join repaired pictures ([71e5f037](https://github.com/RamazanKara/Rubylight/commit/71e5f037324d34c1bc6062a13cd36b9f88a66500))
- Preserve fine lines and colour when shrinking Vulkan pictures ([dbece64a](https://github.com/RamazanKara/Rubylight/commit/dbece64a5a95ccadef158572c487e82a1f151507))
- Ignore X11 damage outside the selected monitor ([cb9a57fc](https://github.com/RamazanKara/Rubylight/commit/cb9a57fc86f9f7fe7dc3172eb197eba94e9a8ebb))
- Wait for the next window instead of polling an empty capture ([bcbb85bb](https://github.com/RamazanKara/Rubylight/commit/bcbb85bb1ace025b53562832091184fee128e2ac))
- Retry a missing Vulkan frame limit after startup ([75eb2744](https://github.com/RamazanKara/Rubylight/commit/75eb27447be1243337ab196685908ebf93a27da5))
- Capture surround channels in speaker mask order ([ea196aa5](https://github.com/RamazanKara/Rubylight/commit/ea196aa5c540647eb1a65852786052b793b1caed))
- Honor the selected PipeWire route through device changes ([54eff549](https://github.com/RamazanKara/Rubylight/commit/54eff5497740fc78351ffbd40a495bc2b35191c9))
- The right number for image compression properties ([cd2491b4](https://github.com/RamazanKara/Rubylight/commit/cd2491b40e289ff01bc2c873d851bc6b5562caab))
- Preserve Gamescope startup and shutdown grace periods ([08893e40](https://github.com/RamazanKara/Rubylight/commit/08893e40b8e3b8bda60d73faa6f3085c169f7382))
- Report non-I/O failures reading menu entries ([6151dbfb](https://github.com/RamazanKara/Rubylight/commit/6151dbfbf50533732cda9218c2ab14f256bf6e17))
- Respect Wayland Caps Lock when typing text ([46c71484](https://github.com/RamazanKara/Rubylight/commit/46c714841d2571ec37d0ceaf0ad1cb29739ece7a))
- Keep input moving when the desktop stops answering ([b0f2e6af](https://github.com/RamazanKara/Rubylight/commit/b0f2e6af9867dcd8bd52b15e3bf4bc757243c69f))
- Restore audio defaults within one metadata generation ([0227a28a](https://github.com/RamazanKara/Rubylight/commit/0227a28ac8d51f4ddaebc41697e7b9b87cc553e8))
- Type with the mapped physical level-three key ([b0071ffa](https://github.com/RamazanKara/Rubylight/commit/b0071ffa31092b702558aabb8914fc9c11bf19c4))
- Sample pointer and menu colours after composition ([824cf00b](https://github.com/RamazanKara/Rubylight/commit/824cf00b73cac878c2790fcbb5a7f5c0397e2806))

**Setup and updates**

- A file still in use during an update goes at the next restart ([725a142e](https://github.com/RamazanKara/Rubylight/commit/725a142e8b2cb225b6d472a0001b82279981086f))
- Verify driver backups before removing competing packages ([5598620b](https://github.com/RamazanKara/Rubylight/commit/5598620bb62c11fcdc93ac10123fbfa575d058c8))
- Keep the Windows restart notice across host restarts ([b00f8bd5](https://github.com/RamazanKara/Rubylight/commit/b00f8bd5c4341dbb74241b41a163b198bf8434b8))
- Register the version of the installed program during repair ([b92937bc](https://github.com/RamazanKara/Rubylight/commit/b92937bc2a6b16607d7df6363c2069e383beb4a2))
- Defer uninstaller cleanup until the last dialog closes ([58cd53f0](https://github.com/RamazanKara/Rubylight/commit/58cd53f09e8c5277ab848113cb9f0467ab61aec3))
- Keep the maintenance check scoped to open games and Work ([4a503cfa](https://github.com/RamazanKara/Rubylight/commit/4a503cfa97d473338c05969e5b2089b0a260bb7a))
- Drop replaced processes from session snapshots ([5b783508](https://github.com/RamazanKara/Rubylight/commit/5b783508861c3c738898c77d7bb94d4262299125))

**Privacy, support and logs**

- Keep one history bucket per elapsed second ([4d649e5a](https://github.com/RamazanKara/Rubylight/commit/4d649e5a2b4c39147cf7faf387f9cecac7b33309))
- Hide private library and network lists in diagnostics ([ea96802c](https://github.com/RamazanKara/Rubylight/commit/ea96802cb809890326c50437328bb663d92a5f6b))
- Unlink Linux support archives before streaming ([9c3b5751](https://github.com/RamazanKara/Rubylight/commit/9c3b57518aee553b2b2860d0f6d4ff869d8790ad))
- Keep a complete first line at the tail boundary ([82c17636](https://github.com/RamazanKara/Rubylight/commit/82c17636cf642f5a5298145837184b2fe8a318a2))
- Stop retrying when the last poll delay consumes the wait ([0384f955](https://github.com/RamazanKara/Rubylight/commit/0384f9556cc6ef016dd8c204260d4321e4a094e2))
- Follow display changes while the Windows curtain is up ([6c2a32b3](https://github.com/RamazanKara/Rubylight/commit/6c2a32b384e1185d9b769c737cdfdaa7168666f3))

</details>

## New in 8.1.4

**The picture of virtual displays takes a faster way through your graphics card. The console is calmer and shows only the settings that do something, and controllers come back sooner when their driver restarts.** It works with the Nightjar you have.

#### Thank you!

- **@digitalrelicFM** sent the log that showed why 4K HDR stuttered on Radeon RX 9000 cards ([#370](https://github.com/RamazanKara/Rubylight/issues/370)). It led us to the faster way that every graphics card now gets.
- **@VirtualGIT20** recorded the same game in 8.0.2 and in 8.1.3 and compared them picture by picture ([#144](https://github.com/RamazanKara/Rubylight/issues/144)). We tested the new way at 480 Hz because of it.

Found something yourself? [Tell us](https://github.com/RamazanKara/Rubylight/issues/new/choose), the next version may well have your name in it.

#### What's new

- **A faster way for the picture.** On Windows 11 24H2 or later, a virtual display now sends its picture through the graphics card's compute queue: beside your game, not behind it. In our measurements each 4K HDR picture was ready 0.6 to 1.3 ms sooner than in 8.1.3. With graphics built into the processor, copying one took about 3 ms instead of 34 while a game used all of it. It is on by itself with every graphics card, also one built into the processor. Should a card ever be slow with it, Rubylight goes back to the earlier way by itself and tells you.
- **Settings show only what does something.** Encoder, touch, sound and controller settings appear with the choice they belong to and leave with it. Your values are kept, and search still finds every setting. Capture method lists only what your PC can run.
- **A calmer console.** Dialogs, notices and folded sections open and close smoothly. Buttons answer the moment you press them and keep their size while they work.

#### Different after updating

- **D3D12 copy queue for virtual displays** is now called **D3D12 for virtual displays**. Your choice is kept.

#### Fixes

- **4K HDR on Radeon RX 9000 cards.** In 8.1.3 the picture of a virtual display went through the card's copy engine, which can be very slow with 4K HDR there, so streams stuttered and lagged. Rubylight no longer uses that engine. If you changed **D3D12 copy queue for virtual displays** because of this, set it back to **Automatic** ([#370](https://github.com/RamazanKara/Rubylight/issues/370)).
- **Your controller comes back sooner after a driver restart.** If the driver behind the controller, keyboard and mouse restarted during a stream, Rubylight could in some cases keep the lost controller open itself, and Windows then waited until the stream was over. Now the host lets go, and they normally come back within seconds.
- **On Linux, programs that are just starting end with the session too.** One that was being started at the very moment a session ended could keep running in the background. It is now asked to close like the others.

## New in 8.1.3

**Rubylight lands on Linux, SteamOS included! One command turns your Linux PC into a streaming host. Give games a screen of their own with Gamescope, and on most distributions open a private desktop from Nightjar. And on Windows 11 24H2 or later, virtual displays get their own fast lane through the graphics card, on NVIDIA and on every Radeon card.** Update Rubylight and Nightjar together and enjoy it all.

#### Thank you!

**Rubylight on Linux began with two of you:**

- **Joar Fogler** (@JorreFog) brought Rubylight to Linux, and the host in this release is built on that work ([#337](https://github.com/RamazanKara/Rubylight/pull/337)). A first contribution, and what a first one. Welcome!
- **ouryuk** (@ouryuk) gave every game a screen of its own with Gamescope ([#366](https://github.com/RamazanKara/Rubylight/pull/366)), and taught Rubylight to clear away stuck game sessions and to ride out a busy network ([#365](https://github.com/RamazanKara/Rubylight/pull/365)).

**And you wrote to us:**

- **@jrgiacone** asked for Linux ([#177](https://github.com/RamazanKara/Rubylight/issues/177)), and **@TheoKondak**, **@Re4mstr**, **@maltyjava**, **@MayRedBeWithYou**, **@ch3vr0n5** and **@Squeaks72** offered to test it.
- **@dhaneswaraditto-maker** and **@MarcAlmirallBertran** measured 4K HDR again and again, and showed that the copy engine can slow it down ([#256](https://github.com/RamazanKara/Rubylight/issues/256)).
- **@morrisc348** traced crashing games to RTSS ([#361](https://github.com/RamazanKara/Rubylight/issues/361)), and **@magarcia-dev** read out five crash files that all named VirtualBox's mouse driver ([#362](https://github.com/RamazanKara/Rubylight/issues/362)).

Lenny, Karan Misra and harleybong made Nightjar better, and [its notes](https://github.com/RamazanKara/nightjar/releases/tag/v8.1.3) thank them. Found something yourself? [Tell us](https://github.com/RamazanKara/Rubylight/issues/new/choose), the next version may well have your name in it.

#### What's new

- **Rubylight for Linux is here.** Paste one line, and your Linux PC streams to your phone, your TV and every other screen you own:
  `curl -fsSL https://rubylight.de/install.sh | sh`
  It finds the right package for Ubuntu 24.04, Debian 13 and Fedora 40 or newer, openSUSE Tumbleweed and Arch, on 64-bit Intel and AMD processors, and opens the console. New versions come through the console or Nightjar, or by themselves with **Install automatically** once the PC is idle. [Get started](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux-install.md).
  - **Your games, your desktop, any device.** Pair Moonlight or Nightjar, pick a game and play. Radeon, GeForce and Intel graphics do the encoding. On Fedora and openSUSE, Radeon cards need [another Mesa package](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux-install.md) for H.264 and HEVC. Thanks to **Joar Fogler** (@JorreFog, #337).
  - **SteamOS 3.8 or newer? Same line, no password.** Rubylight moves into your home folder and streams Game Mode and Desktop Mode. A SteamOS update leaves it alone, and one command takes you back to the version before. Game Mode streams at the display's own resolution, in SDR and without a mouse pointer. [How it works](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux-install.md#steamos).
  - **Give a game its own screen.** Install Gamescope, switch on **Run in a private Gamescope display** for the game, and it runs at exactly the size and frame rate of the device in your hands, with its own sound, while your monitors stay yours. Thanks to **ouryuk** (@ouryuk, #366).
  - **It picks itself up.** Rubylight clears away game sessions that got stuck, and a busy network no longer costs you the picture right away. Thanks to **ouryuk** (@ouryuk, #365).
  - **Your own Linux desktop, from Nightjar.** Work opens a private desktop on your PC with its own apps, keyboard, mouse, clipboard and sound, while somebody else uses the PC. One device at a time is in control. Disconnect, come back later, and everything is still open. It runs offline at 720p30, and what you save in Documents is there next time. It needs [a few extra packages](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux-install.md#optional-features), which SteamOS doesn't have. On KDE Plasma and GNOME, locking the PC disconnects the devices; with lockers such as swaylock, [one command](https://github.com/RamazanKara/Rubylight/blob/main/docs/linux.md#work) does it.
- **A fast lane for your stream, now on NVIDIA and every Radeon graphics card.** Turn the game's graphics all the way up: on Windows 11 24H2 or later, the picture of a virtual display takes the card's copy engine, beside the game instead of behind it. Until now only the Radeon RX 7000 had that. It is on by itself, and if a display stays black or its picture stops with it, Rubylight switches back on its own and tells you. In our measurements a picture took up to half a millisecond longer in light games and about one in 4K HDR. On some cards 4K HDR slowed down more in earlier versions ([#256](https://github.com/RamazanKara/Rubylight/issues/256)): if it feels slower, set **D3D12 copy queue for virtual displays** to **Off**.
- **First in line on NVIDIA, too.** Rubylight's display driver now copies your picture at the highest GPU priority, as it always has on AMD. A game that fills the card can lose some frames to it, so that your stream keeps moving. **High GPU priority for capture** turns it off.
- **Frame limits on NVIDIA, now without RTSS.** Is RTSS missing? No problem: Rubylight sets the NVIDIA driver's own limit to your stream's frame rate and puts yours back afterwards, even after a crash. A game that was already open may need a restart.
- **See what limits your game.** Stream details name the limiter, its rate and the reason. If nothing on the PC can limit games, the console tells you how to fix it.
- **RTX Video shows its price.** Stream details name the delay RTX Video enhancement and RTX HDR add to every picture, and the stream tells you when RTX Video takes too much of a picture's time.

#### Different after updating

- **Work asks a person, never an assistant.** While an assistant controls the PC, has paused or is waiting for control, Rubylight doesn't ask whether a device may open Work. End the assistant's control first.

#### Fixes

- **Smoother 120 fps on displays with variable refresh rate.** Under heavy load, pictures could go out half a frame late for seconds at a time. Rubylight now picks a better moment for each one: late pictures nearly halved in our test streams, from 197 to 103. The gain varies from stream to stream, and when Windows hands pictures over unevenly, one can wait about 1 ms longer, at worst 3.
- **Rubylight no longer starts RTSS just to put your frame limit back** ([#361](https://github.com/RamazanKara/Rubylight/issues/361)), and your own limit comes back even when you open RTSS again during a stream.
- **PyroWave holds up over Internet Play.** Rubylight now fits its packets to the tunnel, so error correction protects the most important parts of the picture there, too.
- **Hi-Res audio keeps every sample,** also when Windows delivers several packets at once.
- **A still screen recovers up to a frame sooner** when a device asks for a fresh picture.
- **No more Windows crash at the end of a stream** on PCs with VirtualBox's mouse driver: with **Mouse driver mode** on **Automatic**, Rubylight leaves out the virtual mouse, touchpad and Steam controller there, and the stream card says what to remove to get them back ([#362](https://github.com/RamazanKara/Rubylight/issues/362)).

<details><summary>Under the hood</summary>

- The log names every step between the start of a stream and its first picture, and how long the display driver's copy takes.
- If the graphics card is ever reset with the new GPU priority, or the encoder keeps stopping, Rubylight goes back to normal priority by itself and says so on the stream card.
- If a display stays black with the copy engine, its picture stops, or the graphics card is reset twice, Rubylight goes back to D3D11. Radeon graphics built into the processor stay on D3D11.
- On Radeon, common 4:2:0 and PyroWave streams convert colors with a smaller shader that takes less time on the graphics card. The stream starts with the general shader and switches once the driver has the smaller one ready.
- On Radeon, the host reuses the converted picture while both the desktop and the on-screen menu stay still.
- The host skips unnecessary capture timing calculations and sender wakeups. Quick Sync submits color conversion and the graphics card copy together.
- Collecting input statistics releases the input lock before sorting. Hi-Res PCM skips the extra audio conversion when controller haptics and speaker mirroring are off.
- On Linux, a Work picture and a microphone block that are ready together: the picture gets up to 0.25 ms to finish first.

</details>

## New in 8.1.2

**Somebody can now play a game from your PC on their own device while you go on using the PC. And if a game hangs the graphics card, your stream has a good chance to go on by itself.** Update both Rubylight and Nightjar.

#### What's new

- **Games in the background ([#335](https://github.com/RamazanKara/Rubylight/issues/335)):** A game runs in a Windows session of its own, with its own picture, sound and controller, for one device at a time. You keep your screen, your sound and your programs. Under **Workstations → Set up → Port, sound and view**, turn on **Isolated audio playback** and **Games in the background**, then **Stream in the background** for the device or game. It needs Windows Pro, Education or Enterprise, Workstation Mode switched on with at least one approved application, Rubylight's gamepad driver and Nightjar on the device. The library entry has to start the game's own `.exe`: entries that go through Steam or another launcher, and games with anti-cheat, stay closed. Disconnect controllers from the PC first: one that is connected there or used in another stream keeps the game from starting. A controller connected later, a change of the PC's sound or an ordinary stream with sound ends it, so save often. [How it works](https://github.com/RamazanKara/Rubylight/blob/main/docs/workstation-mode.md#faq).
- **A stream can survive a game that hangs the graphics card:** Rubylight leaves the card alone while it doesn't answer. If it answers again within 15 seconds, the stream usually goes on by itself. If not, the stream ends and Nightjar says what happened and what to do. Before, the picture could stay frozen for more than a minute. A game in the background is less patient: it closes after about 12 seconds.
- **Home says when Rubylight had crashed, and where:** It names the file, such as a graphics driver's, until you dismiss it. The support bundle carries the details without the memory dump.
- **Repair the virtual gamepad driver with one click:** Home says when it is missing or doesn't start, and why. **Set up again** repairs it without the installer.
- **Choose how the PC presses keys:** **Keyboard driver mode** works like the setting for the mouse. If your PC crashes when a stream ends, set both to **Windows injection** and switch **Native touchpad gestures** off. Rubylight then connects no virtual keyboard, mouse or touchpad ([#362](https://github.com/RamazanKara/Rubylight/issues/362)).
- **The console lists the PC's Tailscale, WireGuard and ZeroTier addresses,** with Rubylight's port, so you can add the PC in Nightjar from outside your home.
- **The host says when the graphics card is full:** The stream's details and **Help & diagnostics** name it and what helps, such as a frame rate limit in the game.

#### Different after updating

- **The virtual mouse and keyboard stay for 15 seconds after the last stream** and then leave one after the other. All keys and buttons are still released at once.
- **The PC stays awake while a device has Work in front,** unless it runs on battery.

#### Fixes

##### Workstation
- **Workstation Mode and games in the background start on PCs with Modern Standby,** which many laptops have ([#364](https://github.com/RamazanKara/Rubylight/issues/364)). They used to stop right after the sign-in. The PC also has ten seconds instead of two to finish it.
- **Work and games in the background are ready by themselves after a restart of the PC.** Rubylight checks Work about ten seconds after you sign in to Windows with your password, as soon as nothing streams or plays. Until now, Work stayed off after a restart until you started that check yourself under **Workstations**.
- **You can go on working when the pointer leaves the program on Work's full desktop.** Moving it over a title bar, the taskbar or another window could end your input. Text can be marked beyond the edge of the window, and a click beside the program does nothing.
- **Long drop-down lists scroll with the mouse on Work's full desktop.** A press on the arrow of such a list's scroll bar could end your input.
- **Work is still there after the PC slept,** and it no longer ends when a busy PC is slow to release a key.
- **Other programs keep moving while one opens a window:** They stood still for about 0.7 seconds in our test, now it's about 0.3.
- **Ending Work no longer blocks the page,** windows of odd sizes are sharp, and Work waits a moment for a program that is just being updated instead of starting without it.
- **Work's setup no longer asks for what you can't do yet:** Checks that only run when you turn on Work say so.
- **Work says when Credential Guard is in the way,** instead of asking you to sign in again.

##### Displays
- **Your monitors stay the way you set them ([#363](https://github.com/RamazanKara/Rubylight/issues/363)).** When the PC was shut down during a stream and a monitor then refused its old resolution, Rubylight kept putting the old layout back, even over your own change in Windows. Once Rubylight has run for a few seconds, a monitor you turn, move or give another resolution stays that way, and a resolution it keeps refusing is left alone after a few tries. **Reset** beside **Display memory** (**Advanced → Troubleshoot → Displays**) no longer fails when a monitor refuses.

##### Streams
- **Clearer H.264 on Intel graphics (Quick Sync):** Dense foliage and other fine detail could stay blurred with much of the bitrate unused, and at a low bitrate the picture could stand still for good. The host notices both and gives the encoder more room.
- **PyroWave no longer stays away until a restart:** When the PC's check of it fails, it runs again while no stream runs, less and less often, and the console says why PyroWave isn't offered.
- **Sound comes back to the PC when you use it:** After a device left the Desktop, a program that kept playing could hold the sound on the virtual speakers. Using the PC's own keyboard, mouse or touch screen now brings it back at once.
- **The first tap opens the keyboard** on a phone or tablet, also in a program that opened behind another window ([#338](https://github.com/RamazanKara/Rubylight/issues/338)).
- **Started without administrator rights, Rubylight says at once that a controller can't work,** instead of hanging for 12 seconds.
- **Rubylight starts with one IPv6 address as its Listen address.** Until now it stopped right at the start.

## New in 8.1.1

**With Nightjar 8.1.1 on a computer, Work no longer stays black, and its windows show about 30 pictures a second instead of 3 to 8. You can choose from many covers for every game, and streams from older Intel graphics start much sooner.** Update both Rubylight and Nightjar.

#### What's new

- **Work's windows move much more smoothly:** In our test, a window that changes all the time showed about 30 pictures a second, also with sound and with three such windows open. With 8.1.0 it was 8, or 6 with **Isolated audio playback** on, and 3 each with three windows.
- **Choose from many covers:** With your own free SteamGridDB key (**Settings → Games → Covers**), **Find cover** on a game's page in the console lists what SteamGridDB has for it, beside the cover from IGDB. It works for every entry, also for **Desktop**, and you can tell games of the same name apart by their year.
- **Switch on generated frames while you play:** With Lossless Scaling on the PC, Nightjar's Control Center now has **Generate frames** and a **Game frame rate** for the game you're playing, and the PC remembers both for each game. Generated frames add delay, so leave them off where a fast reaction counts.
- **No more grey picture for Desktop:** Nightjar and the console draw their own tile for **Desktop** and **Steam Big Picture** instead of blowing up the old one. If you choose a cover, every device shows it.

#### Different after updating

This changes without you choosing it.

- **Locking the PC disconnects devices from Work:** When somebody locks the PC, every device is disconnected and Nightjar says why. Your programs stay open, and a permitted device can open Work again at any time, also while the PC is locked; only one that needs approval at the PC waits for the unlock. A PC that locks itself, after idle time or a screen saver, disconnects nobody. The switch **Disconnect on PC lock** is on at first. It had no effect in earlier versions, so please check it if you relied on it.
- **Less delay and fewer hitches beside a heavy game on a Radeon RX 7000:** **D3D12 copy queue for virtual displays** (**Settings → Display → Streamed display**, Windows 11 24H2 or newer) is now on **Automatic**, which uses it on these cards. In our tests with the card completely busy, a picture of a 1440p stream usually got through the PC in 3 ms instead of 20, and gaps of more than 50 ms came 3 times in 36 seconds instead of 105. In return, each picture takes about half a millisecond longer at 4K while the card is idle, and about one in 4K HDR. With another card you can turn it on yourself, but some lose far more in 4K HDR. A choice you saved before stays. If a display stays black with it, Rubylight goes back by itself.
- **Generated frames follow your screen and HDR:** If you use Lossless Scaling without a target of your own, frames are now generated up to the stream's frame rate or the refresh rate of your screen, whichever is lower. Its **Recommended** profile now turns HDR support on for HDR streams; before, it was always off.

#### Fixes

##### Workstation
- **Work could stay black in Nightjar on Windows, Mac and Linux ([nightjar#443](https://github.com/RamazanKara/nightjar/issues/443)):** The repair is in Nightjar, so update it to 8.1.1.
- **Work starts at the first try:** If a program changed its window while it opened, Work could refuse to start, and only another try worked. Rubylight now keeps looking for up to five seconds.
- **Come back to Work while its program is minimized:** If you left Work and no window could be shown when you came back, you stayed locked out until somebody ended Work at the PC. Now you get in, and a window appears as soon as there is one to show.
- **Approved apps can update themselves again:** Workstation kept their files locked for as long as Rubylight ran, so an app's own updater couldn't replace them. Now they are locked only while Work is open. It stays open after you disconnect, until you end it.
- **Dialogs work in Work's app windows:** As soon as a program opened a dialog such as **Save as**, its window lost its picture and the dialog never came. Now the dialog opens as a window of its own. While it opens, that program's picture stands still for a little over a second.
- **Windows stay where you put them on a computer:** When another Work window opened or closed on the PC, all of them closed and came back, and lost their place and size. Now they stay open. This needs the new Nightjar, too.
- **Work no longer ends when a window changes at the wrong moment:** If a program opened a message or closed a window just as the PC listed the open programs, all of Work could end. Now it goes on.
- **Work can be ended even if Windows takes its time:** If Windows needed more than 15 seconds to sign Work out, **End** and **Retry cleanup** failed until Rubylight was restarted, and updates waited. Now Rubylight asks again by itself until Work is gone.
- **The Workstations page says that Work is ready while a session is open,** and names an approved app that Work couldn't open. It used to say "Work cleanup is pending" the whole time.
- **Programs in Work hold each other up less:** When one opens a message, the pictures of the others still pause, but for a shorter time than before.
- **One window no longer stops all the others:** If a program closed its window at the wrong moment, the pictures of all other programs stopped for a few seconds, and a window outside every screen kept new ones from appearing. Neither happens any more.
- **An open menu no longer locks you out of a program:** After a right click in some older programs, neither keys nor clicks arrived any more. Now the next key press or click closes the menu, and you go on.
- **A drop-down field no longer locks a window in Work:** After a click on one in some dialogs and older programs, neither keys nor clicks arrived until another window opened. Now you can choose with the arrow keys or letters and go on.
- **More programs take your keys in Work:** Some programs keep a small window for suggestions or tool tips ready, even when you don't see it. In Work, they took no keys at all, or stopped as soon as it opened. Now you can type in them.
- **Shortcuts, capital letters and the number pad work in Work's programs:** Programs there didn't notice a held Ctrl, Alt or Shift, so Ctrl+C typed a c, and the number pad moved the cursor instead of typing digits. A click with Ctrl or Shift held now marks several files, too. In dialogs and older programs, Tab or a click in another field no longer ends your input, and a new window has the keyboard at once. Update Nightjar to 8.1.1, too.
- **The first sound in Work starts at once.** It could take ten seconds.

##### Lock and sign-in screen
- **Xbox controllers work at the lock screen again after a second Windows session has closed:** After "I forgot my PIN", after another person had signed out and, with Workstation on, at every start of Rubylight, a controller connected afterwards did nothing there and in Windows' menus. An installed Rubylight now repairs this by itself, also for a controller that is already connected. Thanks to **sparky3387** (@sparky3387, [#324](https://github.com/RamazanKara/Rubylight/pull/324)).
- **Enter your PIN with the controller (Windows 11 24H2 or newer):** Windows' number pad for controllers didn't come up when a stream started while the PC showed its lock screen picture. Now it does, and such a start takes a moment longer. Thanks to **sparky3387** (@sparky3387, [#351](https://github.com/RamazanKara/Rubylight/pull/351)).
- **Windows' number pad for controllers has the right size on the stream,** also when it was last used at another resolution. Thanks to **sparky3387** (@sparky3387, [#355](https://github.com/RamazanKara/Rubylight/pull/355)).
- **A stream comes back after "I forgot my PIN" (Android):** Signing in again that way moves Windows to another session, which ended the stream. Nightjar now reconnects by itself, back into the same account, and starts your game again. Thanks to **sparky3387** (@sparky3387, [#350](https://github.com/RamazanKara/Rubylight/pull/350)).

##### Games, controllers and displays
- **A connected controller no longer stops a stream:** With **Controller input** off on the PC, Rubylight refused the whole stream to a Nightjar device with a controller. The same happened to Nightjar on a computer or Steam Deck that was paired as **Watch only**. Now the stream starts, just without the controller.
- **Controller input off now counts for emulators, too:** They could still read a device's controller through the **Emulator motion server**, although **Controller input** was off for the PC, the device or the app.
- **Your phone's keyboard opens where it stayed closed ([#338](https://github.com/RamazanKara/Rubylight/issues/338)):** A tap now also opens it for a text field on a page in Chrome or Edge after you used the address bar, and for one in a window you've just moved.
- **Quick Suspend works on a PC with PunkBuster ([#342](https://github.com/RamazanKara/Rubylight/issues/342)):** PunkBuster's service waits in the background all the time, and that alone kept every game from being paused. Rubylight now ignores it until PunkBuster really watches a game.
- **Quick Suspend names the anti-cheat in Nightjar:** When one keeps a game from being paused, you see which. You no longer have to look it up in the log.
- **The controller type "Xbox 360 (works without focus)" comes back sooner** when Windows starts its driver late, for example right after the PC woke up. Rubylight tries again after 3 seconds, then 6, 12 and 30. Before, it always waited 30.
- **On laptops, the first HDR stream could fail to start,** and an SDR stream after it could change the laptop's own screen resolution. Both are fixed. If 8.1.0 left your laptop's screen at the stream's resolution, set it back once in Windows' display settings. If Windows refuses HDR, the stream comes in SDR and the console says so.
- **Monitors stay off with the Exclusive layout:** One that comes on during a stream goes off again, so you no longer see an empty desktop instead of your game. That counts for one you switch on yourself, too; after the third time in five minutes, it stays on. Thanks to **sparky3387** (@sparky3387, [#352](https://github.com/RamazanKara/Rubylight/pull/352)).

##### Intel graphics (Quick Sync)
- **Streams from older Intel graphics start much sooner:** On a PC with Intel UHD 620 graphics, the driver took about ten seconds to get ready for the first picture, and some devices gave up in that time. Rubylight now gives it a much smaller job: in Intel's own compiler for these chips, an eighth of the time for SDR and a third for HDR.
- **The bitrate you set counts ([#257](https://github.com/RamazanKara/Rubylight/issues/257)):** An older driver accepted a change during a stream but kept the old bitrate. Rubylight now starts the encoder again with the new one, so expect a very short hitch. With H.264, a stream also no longer fails when it needs less than Intel's lowest bitrate, about 2.1 Mbps at 1080p and 60 fps, and runs at that one instead.
- **A sharper H.264 picture:** The encoder now gets the room it needs to use the bitrate you set. In return, the first picture after a hard change of scene or a lost picture can take about 20 ms longer. Nightjar also shows the bitrate that is really used.
- **Fewer coarse pictures, less work:** A game slower than the stream, and with HEVC most lost pictures, no longer cause a complete new picture that looks coarser for a moment. Pictures also stay on the graphics card now instead of being copied to the PC's memory and back.

##### Console
- **Search opens with one tap on a phone ([#338](https://github.com/RamazanKara/Rubylight/issues/338)),** and the keyboard comes with it.
- **Opening this PC to guests can no longer freeze Rubylight:** If a device started its own stream at that moment, Rubylight could stop answering until it was restarted.
- **The co-op helper's link leads to the right page:** Where the console says that the co-op helper can't run on this PC, the link now opens the guide to installing Rubylight, which the helper needs.

<details><summary>Under the hood</summary>

- Work still checks before every picture that its window is an approved one. The slow check of the whole session, with both sign-ins, now runs beside the pictures and the sound, twenty times a second, and stops them if it fails. Before an input route opens, it is done in full again.
- The log says when the PC agrees to show Work to a device, and why a window gives no picture.
- The log shows how long a virtual display's pictures took to copy, every 30 seconds and at the end of a stream.
- The log says whether Quick Sync's pictures stay on the graphics card and, if not, why. It also says when an H.264 bitrate is raised to Intel's lowest.
- After a crash, the next start usually writes into the log when and where it happened. A support file then says so without the memory dump, which can hold private data.

</details>

## New in 8.1.0

**Rubylight 8.1 keeps your game on its display when the connection drops, starts Steam games with each player's own account, and helps with HDR in Elden Ring and similar games. Nightjar 8.1 has a new look on every device.** Update both: several of the new things need Rubylight and Nightjar 8.1.

#### What's new

- **Nightjar 8.1 looks new everywhere:** Home opens with the game you played last, and one button resumes or starts it. The menu over your game has the new look too, and Nightjar's icon is now red. [All changes in Nightjar](https://github.com/RamazanKara/nightjar/releases/tag/v8.1.0).
- **Your game keeps its display through a dropout:** When a device loses its connection, its virtual display now stays for up to a minute while Nightjar tries to come back. Before, it went after three seconds, and some games closed with it. Leaving a stream yourself works as before.
- **Everyone plays with their own Steam account:** Choose one for a device or a game in the console, and the PC restarts Steam with it before the game starts. It uses accounts Steam already remembers, never sees a password, and never interrupts a running game, a download or someone using Steam at the PC. Two minutes after the stream, the earlier account comes back. Off until you choose one.
- **HDR in Elden Ring and similar games:** Elden Ring, Sekiro, Armored Core VI, the Resident Evil 2 and 3 remakes and Atomfall ask the graphics card, not Windows, for an HDR display, so their HDR option stays grey on a virtual one. Their page in the library now says what helps. With an HDR monitor, a TV or a dummy plug that reports HDR connected, one click streams the game from there, with Undo. If the colors look washed out, **HDR picture** can read the game's picture as HDR10.
- **A controller that keeps working when the game isn't in front ([#224](https://github.com/RamazanKara/Rubylight/issues/224)):** Stream a game to a tablet while you work on the PC. Choose the controller type **Xbox 360 (works without focus)** for the game or device that needs it. Every open game on the PC that reads Xbox controllers then receives its input.
- **The console in your language:** The console, the browser player and the guest page come in German, Spanish, French, Italian, Japanese, Korean, Polish, Brazilian Portuguese, Russian, Turkish, Ukrainian, Vietnamese, and Simplified and Traditional Chinese. The translations are made with AI help, and corrections are welcome.

#### Also new

- **The PC's screen follows your foldable ([#275](https://github.com/RamazanKara/Rubylight/issues/275)):** Open or close it during a stream, and its virtual display changes to the other screen's size, without bars and without a reconnect. Choose **Screen size** as the resolution in Nightjar 8.1. If Windows or a game doesn't take the size, the picture is scaled as before.
- **Streams start sooner:** With Rubylight and Nightjar 8.1, the first picture came 0.53 seconds after **Play**, instead of 0.72 with 8.0.2, and the sound sooner by as much. We measured that on a handheld over Wi-Fi, with everything already running.
- **See a waiting update before you press Play:** Nightjar shows when a Steam game still has an update to download, how large it is and how far it is.
- **Find out why a stream stutters:** **Help → Graphics card check** tries a few made-up streams in about a minute and shows which codecs work and how long a picture takes; nothing is sent anywhere. When a device keeps losing pictures for a few evenings, the console suggests a lower bitrate for it, with the numbers and Undo.
- **Let your AI assistant look at it ([#320](https://github.com/RamazanKara/Rubylight/issues/320)):** Turn on **AI troubleshooting** under **All settings → Advanced** and connect an assistant. It reads the measurements, not the screen, and you allow each access for one hour. Nothing changes until you press **Apply**. Off by default; what it reads usually goes to your assistant's provider. [How it works](https://github.com/RamazanKara/Rubylight/blob/main/docs/ai-troubleshooting.md).
- **Better play in the browser:** On a phone or tablet, the play page and guest links have **On-screen controls**: sticks, D-pad, buttons and triggers over the picture. The page remembers the volume, can swap A and B, and X and Y, for Nintendo controllers, and says what a device may do.
- **More than four controllers:** Windows shows most games only four Xbox controllers, so the fifth did nothing. From the fifth on, games now get a DualShock 4, which many of them also read.
- **HDR10+ with packed 4:4:4 ([nightjar#315](https://github.com/RamazanKara/nightjar/issues/315)):** HDR streams with full color packed into HEVC or AV1 now carry the brightness of each scene for devices that ask for it.
- **Settings are easier to find:** Typing "dummy plug", "turn off monitor" or "black bars" finds the right one; the words are English only. A setting that needs a restart says so beside it until you restart.
- **Ready for package managers:** Setup remembers which one installed Rubylight, and **Settings → This PC → Updates** names its command.

#### Different after updating

These change without you choosing them.

- **After a lost connection, the virtual display stays for up to 60 seconds instead of 3.** If your monitors are off during a stream, they can stay dark that long too. They come back at once when you use the PC's keyboard or mouse. A **Display restore delay** you chose yourself still applies.
- **The fifth and later Xbox controllers are a DualShock 4 for the game.** The first four, and a controller type you chose, stay as they are.
- **The console follows your browser's language.** Pick another, or English, under **Settings → This PC → Console language**.
- **An invited friend sees only the game being played,** no longer the names and covers of all your games. This also holds with Nightjar 8.0.1.
- **In Nightjar, Keep Wi-Fi awake is off,** also if you had turned it on in 8.0. [When to turn it on again](https://github.com/RamazanKara/nightjar/blob/main/docs/stream-health.md#frames-in-bursts).
- **Wi-Fi streams remember their speed for seven days per device,** so that the next one gets going sooner. **Reset network history** forgets it.
- **Tips about a device that keeps losing pictures are on.** Turn them off under **All settings → This PC › Stream tips**.
- **The portable package needs administrator rights for virtual controllers, the virtual mouse and keyboard, and USB devices:** Start it with **Run as administrator**. Without them, keyboard and mouse still work through ordinary Windows input, and a stream that asks for a virtual controller says what is missing. This is part of security improvements for the virtual input driver and the USB driver. An installed Rubylight streams as before.
- **Opening `sunshine.conf` or the crash dumps of an installed Rubylight needs administrator rights,** and so does `usbip.exe` if Rubylight's setup installed it. A copy of `usbip.exe` you installed yourself stays as it is.

#### Fixes

##### Connection and picture
- **The first opening of the menu over your game could stop the picture for seconds with some Intel graphics drivers:** What draws it is now ready about a second after the stream starts.
- **Games that hold 30 fps can move more evenly in Nightjar 8.1 on Android:** With **Balanced** or **Smoothest** video, the PC sends the game's latest picture again in between when Nightjar asks for it. The pictures then show a few milliseconds later.
- **A guest you remove stays out:** That now also holds when their connection dropped just before. Nightjar 8.1 tells them, instead of asking to join again by itself. A guest who only lost the connection still comes back.
- **Removing or blocking a guest ends all their streams,** also when they play on two screens.
- **The PC took dropdowns for text fields ([#338](https://github.com/RamazanKara/Rubylight/issues/338)):** Nightjar then opened the on-screen keyboard for a dropdown in Edge, Chrome or Rubylight's console. The PC no longer reports them. It also tells Nightjar where a text field is once it has slid in, and again after you drag its window.
- **One short Wi-Fi dropout slowed the next half minute:** After a single loss, the PC now returns to its packet speed much sooner.
- **A frame limiter (RTSS) that doesn't answer** holds a stream up for less time.

##### NVIDIA
- **Rubylight closed again and again when NVIDIA's driver crashed ([#340](https://github.com/RamazanKara/Rubylight/issues/340)):** One PC did this at the start of HEVC and AV1 streams with **Static area sharpening** on. Rubylight now sets that option up in another way. If a graphics driver's encoder still crashes as a stream starts, Rubylight comes back without that option or, if it was off, without that codec. The console says so and offers **Try again**.
- **Very high bitrates could end the stream or close Rubylight:** HEVC now stops at 800 Mbps and H.264 at 1000, or higher with full color (4:4:4), the most their standards allow. The console names the rate in use.
- **Realtime GPU priority says what it costs:** It keeps pictures quick beside a demanding game, but the game can lose a few frames per second. A volunteer with an RTX 2070 SUPER reported 66 instead of 70 fps in one test, and about 2 instead of 7 to 9 ms to encode a picture. It stays on. If the game matters more, turn off **Realtime GPU priority (HAGS)** in the encoder settings; off now really means off.

##### Browser player
- **Switching games could quit one you hadn't agreed to:** Only the game named in the question quits now, and every other refusal shows the PC's own reason.

##### Workstation Mode
- **A controller at the PC kept Work closed, and plugging one in ended it:** Work now goes on, also beside a game stream of the same PC. With **Isolated audio playback** on, a game stream that switches the PC's speakers still ends Work.
- **Copied text, files and the last keys got lost:** Rubylight tries again when another program has the clipboard open, and keys typed just before a click into another window arrive.
- **A window that stopped stayed frozen, and closing the last one ended Work:** The window comes back by itself, or Nightjar says why not. Without a window, Nightjar stays connected and shows the next one as soon as it opens.
- **Sound, clipboard and file transfers stopped while a window opened or changed its size:** They go on now.
- **Workstation refused to start without a useful reason ([#332](https://github.com/RamazanKara/Rubylight/issues/332)):** If Windows can't sign in, the message now says what helps: sign out of Windows and sign in again with your password instead of a PIN, face or fingerprint. The host log names the exact step that failed.
- **One program that couldn't be opened kept all of Work closed ([#341](https://github.com/RamazanKara/Rubylight/issues/341)):** Work now starts with the others, and **Workstations** names the one that is missing, such as an app from the Microsoft Store or a program that was moved.
- **Stream in the background could be turned on where it can't work ([#335](https://github.com/RamazanKara/Rubylight/issues/335)):** It keeps normal streams from starting. It can now be turned on only where games can run, and says what is missing. If it is already on, turn it off, or choose **Co-op helper** under **Settings → Games → Play together → Background game mode**. With **Workstation**, games can't run in the background yet.
- **After a failed check, the PC counted as busy for hours, and updates kept waiting:** Rubylight now notices when Windows has closed the check's empty session, and says what the check found.

##### Finding PCs, setup and updates
- **The update to 8.1 waits although nothing is open:** After a failed Workstation check, 8.0 can report an open app by mistake, and restarting Windows doesn't always help. Save your work, then press **Install now** in the console or run the new installer. Both close whatever is still open.
- **Setup and updates no longer stop because of the permissions of `C:\` or of the folder Rubylight is installed in ([#331](https://github.com/RamazanKara/Rubylight/issues/331)).**
- **`--install-dir` with a folder that already holds other files:** Rubylight now goes into its subfolder `Rubylight`, as when you pick a folder in the setup window.
- **Automatic port forwarding failed on some routers, such as KPN's Box 12 ([#344](https://github.com/RamazanKara/Rubylight/issues/344)):** The console showed **Failed** although UPnP was on in the router. Rubylight now asks these routers in the way they expect.
- **PCs with long names never appeared by themselves:** That happened with names of 32 or more Cyrillic letters or 22 or more Chinese characters.
- **`--creds` after a new installation didn't reach the console:** The sign-in is now saved for the installed Rubylight even before any setting was.
- **Drivers:** If an update couldn't replace the virtual display or gamepad driver, Home now names it, says whether the older one still works and which installer repairs it. Before, the console called the update a success. If Windows can't check who signed a driver because the PC is offline, setup says so and what to do. If an update fails and the previous version comes back, setup and the console say that the drivers may already be the newer ones.
- **Leftovers:** An update cut off by a power loss no longer leaves a half-written file behind, and uninstalling removes the registry keys Rubylight created once they are empty.

#### Please try again with 8.1

- **Intel graphics that never showed a first picture ([#257](https://github.com/RamazanKara/Rubylight/issues/257)):** Intel's driver could need over ten seconds to get ready, longer than a device waits. The PC now begins with it while the game still starts. If the picture still doesn't come, please send the host log and your driver's version.
- **A controller while you work in another window ([#224](https://github.com/RamazanKara/Rubylight/issues/224)):** Please tell us which games take the new controller type and which don't.
- **HEVC and AV1 on NVIDIA with Static area sharpening ([#340](https://github.com/RamazanKara/Rubylight/issues/340)):** We think we know why the driver crashed, but it isn't proven. If it happened to you, please turn the option on once more and tell us whether the stream runs.

<details>
<summary>Under the hood</summary>

- **First picture:** The PC opens the graphics card while the game starts, and sets the frame limit while it prepares the display. On NVIDIA and AMD, the encoder is tried once after Rubylight starts, not beside a stream; a driver that fails this test is left out until it or Rubylight is updated. The host log has one line per stream with the time of each step.
- **Input when packets get lost:** With Nightjar 8.1, the next packet repeats every press and release that is still unconfirmed, and the PC applies each one once and in order. Other apps work as before.
- **Wi-Fi pace:** Only the spacing of packets is remembered, never a bitrate, and not for a device that roamed or uses a tunnel. If something is lost on the way up, the stream starts carefully again.
- **HDR picture:** The PC suggests reading a game's picture as HDR10 when it looks like it, and never switches by itself.
- **Controller that works without focus:** It is a device of its own in the gamepad driver and counts among Windows' four Xbox controllers.
- **Static area sharpening on NVIDIA:** Turning it on during a stream starts a new encoder, which briefly stops the picture.
- **Graphics reset on NVIDIA:** Rubylight gives a lost device no more work while it closes the encoder and starts again.
- **Intel without AV1:** The note about missing codecs says when the chip has no AV1 encoder, instead of asking for a driver update.
- **Large libraries:** When nothing changed, the PC answers Nightjar's regular question for the game list with a few bytes. For 3,000 games that saves about 1.3 MB every half minute.
- **Going back to an older version:** Remove Rubylight in Windows Settings under Apps, without the factory reset, then run the older installer. Settings and paired devices stay. An installer that finds a newer Rubylight now says so.
- **Setup for package managers:** `--replace-host` allows it to replace another streaming host, and the exit code says why it stopped. When a game or Work is still open, setup says that, and `--quiet` names `--end-streams`, which goes on and closes it.
- **Workstation checks:** After a refused start, **Workstations** sends you to its setup only when something there has to change. While a check runs, the console says so and no longer asks you to clean up. The sound guidance names the device it uses, Steam Streaming Speakers, and **Isolated microphone** no longer shows as blocked because of the PC's own audio devices.
- **Support bundles:** A user name with an apostrophe, such as O'Brien, is hidden completely.

</details>

Something doesn't work? Please [open an issue](https://github.com/RamazanKara/Rubylight/issues/new/choose) and attach the support bundle (**Help → Download support bundle**). Thank you!

## New in 8.0.2

**Rubylight 8.0.2 makes games smoother when their frame rate doesn't quite match your display, puts your games at the center of a new console, and installs again on Windows 11 PCs where setup refused the system drive.** It also brings back sticks and buttons in older SDL games, and your PC's sound after a stream with a DualSense.

**Please update, above all if you send invites or pairing links.** 8.0.2 closes three gaps in what others can reach on your PC or do to it, listed under **Access** below.

#### What's new

- **Smoother games, and less delay:** When a game runs at or below the stream's frame rate, Rubylight now sends each of its frames once, as soon as it is ready. Before, it held some back and sent others twice. In our test, a 60 fps test picture that didn't quite match the display had 40 % of its frames held back, and now none. The slowest 5 % took at least 17 ms from drawn to decoded, now 7. For games that already hold the stream's own 60 or 120 fps, don't expect a difference.
- **Games faster or slower than the stream:** A game that runs faster than the stream now goes out at even steps, so a 60 Hz screen should repeat clearly fewer pictures. The price: such games, for example at 90 or 144 fps on a 60 fps stream, arrive about 2 to 4 ms later. A game that runs slower than the stream looks sharper, because its pictures now get the bitrate that used to go into repeats. These bigger pictures take a little longer to send: a 30 fps game may arrive about 2 ms later.
- **A console built around your games:** Home shows the running game with its cover, who plays and how well it runs. Settings are one page that opens on **Essentials**, and the search lists settings ready to change. Pairing, game pages, device settings and guest invites are rebuilt to match, on phones too. What used to be **All settings → Picture** is now **Settings → Picture**.
- **Better play in the browser:** Mouse and controller react faster. You can choose the bitrate, switch games, type text from a phone or TV, use your finger as a trackpad, and send keys like Alt+Tab and the Windows key to the PC.
- **Rubylight says what is wrong and what to do:** No sound, no working controller driver or a picture that stopped? Nightjar 8.0.2 now tells you on the device you play on. The tray icon names a problem and opens the page that helps. When one of your settings turns down a pairing, a game or a device, the message says which one and where to find it.
- **Nightjar 8.0.2:** Motion should be more even on Windows for new installations, for about half a screen refresh more delay, and you can switch that off. Keys and clicks reach the PC sooner on Windows and Linux, one button wakes your PC and starts the game, and on Android you can aim by turning your phone. Thanks to **harleybong** (@harleybong, https://github.com/RamazanKara/nightjar/pull/406) for two streaming hosts on one PC and **ouryuk** (@ouryuk, #323) for Raspberry Pi 5 video. [All changes in Nightjar](https://github.com/RamazanKara/nightjar/releases/tag/v8.0.2).

#### Also new

- **Smooth over lost frames:** If you turn this on in Nightjar 8.0.2, the PC sends the movement of the game's camera with every frame, so the last whole picture can keep moving while others are missing. It is off by default.
- **Faster pictures for some wired Linux PCs and TV boxes:** Devices with a small network buffer used to get every picture spread out. With Nightjar, which reports the speed of the device's wired port, pictures that safely fit should now arrive at full speed.
- **Updates without questions:** Setup no longer asks again what you already answered. The tray names a new version and opens **Updates** in the console, and an update started by Rubylight waits up to two minutes for a setup that is still running.
- **Still pictures cost less:** A picture that stops changing is sent less and less often, down to twice a second. On a VRR display it is sent at most 48 times a second, and a still Desktop stays at 48 there, more than the 20 in 8.0.1. An overlay that reads 2 fps on a still screen is normal. **Static screen refresh rate** sets a fixed rate, now also for one game or device.
- **You stay in charge of AI agents:** Using the mouse, keyboard or touch in a stream, or the PC's own touch screen or pen, now stops the PC's AI agent too. A request for control expires after five minutes.
- **High GPU priority for capture can be turned off:** Try it in the encoder settings if your GPU is busy or the picture flickers while a still desktop is streamed. The 8.0.0 notes said this priority was limited to AMD. That was wrong: it was and is on for every GPU.
- **Better support files:** The support bundle now has setup's own logs, and leaves out account names, your own web addresses and the names of devices and games you removed.
- **A plain-text guide on the website:** `llms.txt` lists what Rubylight does and where its documentation is. Thanks to **晏柯（月光AI工作室）** (@stemyk8-ops, #330).

#### Fixes

##### Access
- **Invited friends could see and download your saved clips:** They no longer can, and they no longer see what the PC's AI agent is doing. When an invite's time is over, the PC refuses the device at once, and a stream still running ends within half a minute.
- **A "Watch only" pairing link could give more than watching:** Someone you sent such a link could end up allowed to play, or with full access. A link now never gives more than you chose for it. If you sent one, check that device's access on the **Devices** page.
- **Any device in your network could fill up the PC's memory through the console, without signing in:** The console now refuses such oversized requests.

##### Setup
- **Setup refused to install or update on some Windows 11 PCs ([#331](https://github.com/RamazanKara/Rubylight/issues/331)):** It took a harmless Windows entry in the permissions of `C:\` for an unsafe one.
- **Setup finished although Rubylight didn't start:** It now says so, names the reason and opens its log with one click.
- **A virtual gamepad or display you turned off in Device Manager counted as an error:** Setup now leaves it alone and says why.

##### Controllers and input
- **Only LT and RT worked in older SDL games and menus, such as RetroBat:** Buttons and sticks work too when your controller is connected before the game starts and the PC sees it as an Xbox One or Series controller. If you connect it later, set **Xbox compatibility in SDL games** to **On** for that game and start it again.
- **Forwarded USB devices were unplugged after ten quiet minutes:** A flight stick, security key or flash drive now stays until you detach it or the stream ends.
- **Steam Deck, DualSense and Switch 2 controllers did nothing for half a minute when their USB/IP connection broke:** Rubylight now notices within about two seconds and connects them again.
- **Some virtual controllers showed a full battery:** They now show the level your device reports.
- **A held key typed only one character, or the virtual mouse was gone for the rest of the stream:** Both recover by themselves.

##### Sound, picture and display
- **The PC had no sound after a stream:** That happened with a DualSense, after leaving Desktop, and when a stream took long to close. Your own speakers now come back. If your PC is still silent after updating, choose your playback device once in the Windows sound settings.
- **Sound went missing after a hitch on the PC:** The PC now sends the late part at once, so less of it is lost.
- **Rainbow colors on Radeon with 10-Bit Pixel Format on:** The stream card now says which option to turn off in AMD Software.
- **Settings for one game or device were ignored:** What happens after a stream, and turning HEVC or AV1 off, now count there too.
- **Moving the mouse held up the game with Desktop Duplication:** It no longer does.

##### Sessions
- **Close app on disconnect closed a game you were reconnecting to:** It no longer does.
- **A paused game could not be resumed after you edited your library:** It can now, even when its app was renamed or removed.
- **A stream stuck in a graphics driver blocked every later one:** The PC gives up waiting for it after a minute.
- **Games kept the stream's frame limit when RTSS was busy as the stream ended:** Rubylight now asks RTSS again until your own limit is back or you close RTSS.

##### Browser player
- **Held keys let go by themselves, or Shift and Command stayed stuck:** Held keys and mouse buttons now stay down, and Shift and Command no longer stick.
- **No cursor in game menus with Lock mouse:** The PC's cursor shows again whenever the game shows it.
- **Rumble stopped after one second:** It now lasts until the game changes it.
- **Guests:** One who opens the invite early gets in when you start, and one who switches tabs no longer interrupts the others.

##### Workstation Mode
- **Small things ended the session:** Closing or resizing an app window, one that can't open, or a refused download now stops only that.
- **App windows froze, turned black or ignored typing and clicks:** They keep updating, and input follows you to the window you switched to.
- **A slow viewer slowed you down:** Your picture is sent first now. A viewer whose connection can't keep up is disconnected.

##### NVIDIA
- **RTX HDR did nothing until the next connection:** Turning it on or off should now change a running stream (not one in a browser), and the stream card says why it isn't running.
- **The stream could stutter when the bitrate changed with a driver older than about 551.76:** That should be gone: Rubylight now tells older drivers correctly not to restart the encoder for it.
- **The encoder could restart when a busy game changed its window size, or with very large pictures (the loosest frame size setting, above about 400 Mbps at 30 fps or 800 Mbps at 60 fps):** Both should happen less often.

#### Still open: please try again with 8.0.2

8.0.2 changes something for each of these, but they may not be solved yet. Your answer helps us finish them.

- **A monitor keeps coming back with an exclusive virtual display ([#334](https://github.com/RamazanKara/Rubylight/issues/334)):** The monitor now reaches the limit sooner and then stays on for the rest of the session. The black flashes can still happen until then.
- **Workstation Mode can't open its private desktop ([#332](https://github.com/RamazanKara/Rubylight/issues/332)):** **Workstations** in the console now names the step that failed. Please add the short reason code from the host log to the report.

<details>
<summary>Under the hood</summary>

- **Frame pacing:** A new picture of a source at or below the stream's rate goes out as it arrives. A source counts as faster only when its last 16 pictures say so, and either the last second does too or it has used up a reserve of eight frames. A picture of a slower game gets at most twice the data, and never more than your bitrate allows. More about it is in [performance](https://github.com/RamazanKara/Rubylight/blob/v8.0.2/rust/PERFORMANCE.md#december-22-each-game-frame-once-as-it-arrives).
- **Smooth over lost frames:** The camera's movement costs under 0.1 Mbit/s at 60 fps. The PC works it out and sends it only for a device that asks.
- **Browser play:** Mouse and controller are read every 4 ms instead of once per screen refresh (the mouse in Chrome, Edge and Firefox 148 or later, controllers not in TV browsers). Outside your network, a picture is sent at two and a half times the stream's bitrate instead of 1.25 times. With **Adaptive bitrate** off, a wired PC used to send it all at once and now spreads it over a few milliseconds.
- **Small network buffers:** 4K H.264 and HEVC pictures sent in slices, recovery pictures and streams slowed after packet loss keep the old pace. After the PC's network adapter refuses packets, repair pictures are smaller and slower for a second.
- **Capture:** If Windows refuses Windows Graphics Capture after a slow display change, Rubylight asks once more after three seconds.
- **Display recovery:** A missing HDR profile is retried without applying a completed layout again. The log lists the connected and shown displays when the virtual display comes back.
- **SDL compatibility:** Rubylight passes `SDL_JOYSTICK_RAWINPUT=0` to the game when one to four virtual Xbox One or Series pads are ready before launch. Your own SDL settings take priority.
- **NVIDIA:** After a change of size, Rubylight waits up to three seconds for the last picture before it restarts the encoder. The output buffer fits every picture the settings allow, up to 16 MiB.
- **Settings:** Values the PC doesn't know are refused with the allowed ones, and a resolution written `2560X1440` works.
- **Setup:** App-container entries (`S-1-15-3-…`) in folder permissions are ignored. Untrusted users, groups and owners are still refused.
- **Frame processing:** Fewer frame and packet copies and less repeated parsing and error correction work.

</details>

Something doesn't work? Please [open an issue](https://github.com/RamazanKara/Rubylight/issues/new/choose) and attach the support bundle (**Help → Download support bundle**). Thank you!

## New in 8.0.1

**Rubylight 8.0.1 is a powerhouse follow-up to 8.0.0 — bringing back full AMD AMF and NVIDIA NVENC tuning controls, unlocking native individual Joy-Con (L/R) and custom Guide button chords, expanding Workstation Mode to Windows Education and IoT Enterprise with smarter preflight checks, reviving legacy Intel Quick Sync GPUs, and shipping alongside a packed Nightjar 8.0.1 upgrade across Android TV, macOS, Desktop, and webOS CI!**

#### What's new

- **Full AMD AMF & NVIDIA NVENC encoder controls are back:** Fine-tune rate control, frame limits, adaptive quantization, and split encoding under **All settings → Picture** — or stick with the tuned defaults — plus disable AMD long-term reference frames per device. Existing values still in your config apply automatically again (re-enter any settings removed by an earlier version).
- **Custom Guide button or multi-button chords (#326):** Map any single button or `+`-joined combo (like `lb+rb+y` or `r4`) via the new **Guide button trigger** (`guide_button_chord`, per-device and per-app overridable) alongside **Hold Back for Guide**, cleanly suppressing chord buttons until release across VHF, ViGEmBus, and USB/IP controllers.
- **Native individual Nintendo Joy-Con (L/R) virtual gamepads (#325):** Connecting a single Joy-Con now exposes a dedicated Joy-Con (L) or Joy-Con (R) virtual controller with proper shoulder/SL/SR mapping and upright Right Joy-Con IMU axes, while paired Joy-Cons stay Switch Pro.
- **Hourly update checks by default (#309):** Rubylight now checks for new releases every hour so fixes reach you the same day they ship, with a new **Hourly** option in **Update check frequency** (keeping any custom schedule or **Off** setting intact). Thanks to **Jason Tsorlinis** (@jtsorlinis, #309).
- **Workstation Mode on Windows Education, Pro Education & IoT Enterprise (#327):** Setup and startup now accept Windows Education, Pro Education (including N editions), and IoT Enterprise / LTSC instead of rejecting them before live child-session and isolation checks run.
- **Companion Nightjar 8.0.1 upgrade:** Ships alongside MediaTek Android TV decoder defaults, direct full-range SDR deferral, and a unified **Lowest-latency release method** selector (**Standard**, **Follow PC frame timing**, **Fast V-Sync**, **Immediate**), a fix restoring true 5.1/7.1 surround sound on Desktop and SteamOS (#299), 256 custom touch buttons with preset History & Undo ([nightjar#400](https://github.com/RamazanKara/nightjar/issues/400), [nightjar#401](https://github.com/RamazanKara/nightjar/issues/401), [nightjar#402](https://github.com/RamazanKara/nightjar/issues/402)), macOS Game Mode & SDL3 wakeup fixes ([nightjar#420](https://github.com/RamazanKara/nightjar/issues/420)), Desktop overlay/tab polish ([nightjar#418](https://github.com/RamazanKara/nightjar/issues/418), [nightjar#422](https://github.com/RamazanKara/nightjar/issues/422), [nightjar#429](https://github.com/RamazanKara/nightjar/issues/429)), and a webOS 4.4 legacy playback CI testing build (available as an optional CI artifact ahead of full release distribution). Thanks to **harleybong** (@harleybong, https://github.com/RamazanKara/nightjar/pull/394). Thanks to **harleybong** (@harleybong, https://github.com/RamazanKara/nightjar/pull/426). Thanks to **Karan Misra** (@kidoman, #304).

#### Fixes

##### Workstation Mode
- **Starts and resumes cleanly from idle and detached hosts ([nightjar#428](https://github.com/RamazanKara/nightjar/issues/428)):** Verified idle, ended, or detached Workstation hosts now report ready immediately so **Start** and **Resume** work reliably without disrupting live sessions or masking real isolation blocks.
- **Up-front clipboard preflight & refusal diagnostics:** Workstations Setup now detects Windows Clipboard History and Cloud Sync read-only before startup, surfaces the one-click repair action right away, explains the exact refusal cause (clipboard history/sync, child audio, or child desktop) instead of blaming Independent desktop, and lets you retry verification directly from the footer.

##### Video & Console
- **Intel Quick Sync works on older Intel Media SDK 1.x GPUs (#257):** Older integrated GPUs such as Intel UHD Graphics 620 now initialize hardware encoding instead of failing when legacy drivers do not support API 1.35 or optional coding-option buffers.
- **Web Console Quick Switcher focus & host-guided mobile keyboard panning (#308):** Chromium's UI Automation focus now lands cleanly on the Quick Switcher search box rather than the first result, and the host now shares focused text-field coordinates so mobile clients keep auto-focused inputs above the keyboard.

##### Sessions & MCP
- **Per-stream input activity tracking for automation & idle tools (#311):** `GET /api/rtsp/sessions` now reports per-kind `last_input_ms_ago` (`keyboard`, `mouse`, `touch`, `controller`) while ignoring telemetry, battery updates, and idle motion sensors.
- **MCP Computer Use packaging & spectator polish:** `rubylight-mcp` is bundled cleanly with reconciled spectator display snapping and reliable service pipe discovery.

<details>
<summary>Under the hood</summary>

- **Virtual Gamepad driver profiles:** Dedicated Joy-Con (L) (`057E:2006`) and Joy-Con (R) (`057E:2007`) identities with L/ZL/R/ZR and SL/SR remapping plus Right Joy-Con IMU axis correction (#325).
- **Legacy Intel Quick Sync fallback:** `libmfxhw64.dll` requests minimum API 1.13, gates 10-bit P010 encoding on Media SDK 1.19+ or VPL 2.x, and retries encoder query without optional `mfxExtCodingOption2` / `mfxExtCodingOption` buffers (#257).
- **Text input protocol (`TextInputVersion` 3):** `0x553B` text-field notices optionally carry the focused field's normalized bounding rectangle (`field_rect`, bit 3) so mobile clients can pan inputs cleanly above the on-screen keyboard (#308). `QuickSwitcher` defers `aria-activedescendant` until arrow-key navigation.
- **Workstation status contract:** `GET /api/native/v1/workstation/status` maps idle/cleanly ended/detached verified providers to `ready: true`, pending local approval to `ready: false`, and lost isolation or pending cleanup to `phase: "blocked"` with `ready: false`.
- **Sessions API (`GET /api/rtsp/sessions`):** Exposes `last_input_ms_ago` for `keyboard`, `mouse`, `touch` (touch + pen), and `controller` (`null` when no input of that kind was admitted) (#311).

</details>

## New in 8.0.0

**Welcome to Rubylight 8.0.0 — the single biggest, boldest, fastest release in Rubylight's history!**

Rubylight 8.0.0 transforms your Windows PC from a 4K120 HDR game-streaming host into a complete multi-world streaming powerhouse. Play a fullscreen game at your desk while someone else runs approved Windows apps or a private desktop in **Workstation Mode** over dedicated mutual TLS 1.3 — with zero focus bleed, zero input bleed, isolated app audio, a private virtual microphone, native `PT_PEN` stylus input, bidirectional clipboard, SHA-256 shared folders, and a standalone isolated `/work/` browser client. Connect AI assistants safely through the new standalone **`rubylight-mcp`** server with **human-always-wins guardrails**, instant Windows Raw Input preemption, a zero-blur **AI Agent Active** perimeter HUD, hardware-verified **Spectator** display isolation, and a global `Ctrl+Alt+Esc` kill switch. Take command mid-stream with **Instant Multi-Monitor Switching**, **Instant Replay DVR Clips & Screenshots**, **Live Privacy Curtain (Blank & Poster)**, a **Built-in Desktop Virtual Keyboard**, an **8-Sector Radial Action Wheel**, **Live Visual Settings Previews**, **Blanket Defaults** across a fluid zero-blur Studio UI, **Zero-Nagware Quiet Defaults**, **Intel Quick Sync** codec probing, **Bidirectional Keep Wi-Fi Awake** on by default, and **Apple Silicon native Metal PyroWave GPU decoding** in Nightjar for Mac.

Underneath every single new capability sits a **massive two-round profiling and optimization overhaul** verified in `--release` builds across the entire stack — delivering up to **88.6× faster** Web Console hot loops, **49.0× faster** native HEVC NAL parsing, **39× faster** Host Couch Menu rendering, **37.4× faster** Frame Warp mask generation, **24.7× faster** MCP frame differencing, **18.1× faster** Android Frame Warp packing, **9.8× faster** 1000 Hz Android gamepad input with **0 B/op** GC allocations, **6.7× faster** AVX-512/AVX2 GFNI FEC (`4.74 GB/s`), and **zero** silent regressions across our full hardware validation suite.

| 8.0.0 Flagship Pillar | What Lands Today |
| --- | --- |
| **Workstation Mode (Windows Pro & Enterprise)** | Isolated Windows child session over mutual TLS 1.3 (`rubylight-work/1`), guided Web Console setup with atomic hot-start (zero service restart), multi-window apps + Full desktop consent, native `PT_PEN` pen input, isolated app audio + private virtual mic, bidirectional clipboard, SHA-256 resumable shared folders, granular zero-by-default permissions, resource profiles, and an isolated `:47991/work/` browser client. |
| **MCP Computer Use (`rubylight-mcp`)** | Standalone MCP server (zero `rmcp` dependency in Rubylight or Nightjar), off by default, Approve/Deny session gating, 1-click Console Setup Card, zero-blur teal/amber AI Agent Active perimeter HUD with live 5-action mini-feed, Windows Raw Input instant human takeover (`5000 ms` cooldown + held-input release), global `Ctrl+Alt+Esc` kill switch, verified Spectator virtual display isolation, and opt-in `--dev` E2E diagnostics. |
| **Live In-Stream Control Suite** | Instant mid-stream **Multi-Monitor Switching** (`/api/native/v1/displays`) + Console **Display Topology Preview**, **Instant Replay DVR Clips & Screenshots** (`/api/native/v1/dvr/*`) with dedicated Clips browsers on Console, Desktop & Android, and **Live Privacy Curtain** (`Blank` & `Poster` modes, `/api/native/v1/privacy-curtain`). |
| **Blanket Defaults & Studio UX** | Settings opens on **Blanket defaults** (8 everyday controls across 5 clear groups) with per-PC/per-game overrides neatly separated, live visual previews for HDR, Frame Pacing, Upscaling & Display Layout, unified opaque flat Studio UI (`160–200 ms` reduced-motion-aware transitions, zero blur), Home ruby resume bookmark, **Built-in Desktop Virtual Keyboard**, **Radial Action Wheel**, and **Zero-Nagware Quiet Defaults**. |
| **Two-Round `--release` Performance Overhaul** | Massive measured speedups across host capture, Couch Menu (`33×–39×`), Frame Warp (`37.4×`), MCP vision (`14×–24.7×`), H.264/HEVC parsing (`45×–49×` client / `3.5×–8.4×` host), GF16 FEC (`2.8×` host / `6.7×` client at `4.74 GB/s`), audio DSP (`1.9×–5.65×`), pacing (`2.0×–6.0×`), and 1000 Hz Android input (`9.8×`, `0 B/op`). |
| **Companion Nightjar 8.0.0** | Ships simultaneously across Android, Android TV, Windows, Linux, SteamOS, macOS, iOS (`iPhone Duo` via iOS 27.1 SDK), Apple TV, and webOS — including native Apple Silicon **Metal PyroWave GPU decoding**, Linux `--kms` GPU-first overlay compositing & adaptive vblank deferral, Steam Controller (2026) udev/trackpad support, and GameSir G7 Pro 8K USB support. |

#### Huge Thanks to Our 8.0.0 Community Contributors

Rubylight and Nightjar 8.0.0 are stronger thanks to five community pull requests merged directly into this release:

- **Virtualized Web Console log viewer (#318):** Draws only the visible log rows so scrolling through massive host logs stays effortlessly smooth. Thanks to **Andrea Cappuccio** (@hood, #318).
- **Native Apple Silicon Metal PyroWave GPU decoder (#301, #314):** Ships the native Metal PyroWave GPU decoder in Nightjar for Mac release builds, keeping PyroWave frames on the Apple Silicon GPU from decode through display. Thanks to **Karan Misra** (@kidoman, #301). Thanks to **Karan Misra** (@kidoman, #314).
- **Windows 10-bit SDR & Optimus washout fix (#313, nightjar#403):** Eliminates scRGB swapchain desktop washout for 10-bit SDR streams on Windows SDR and Optimus hybrid displays. Thanks to **Mayank Vijay Kumar** (@mayankvijay123, #313).
- **Play & Quit game for another device's running game (#317, #316):** Offers **Play** (instead of a refused Resume) and a working **Quit game** when another paired device left a game or Desktop running. Thanks to **Ben Clarke** (@bclarke123, #317).
- **SDL audio output-switch deadlock fix (#312):** Switching headphones, USB docks, or monitor speakers mid-stream no longer cuts sound or freezes Nightjar Desktop when leaving the stream. Thanks to **Jason Tsorlinis** (@jtsorlinis, #312).

---

#### What's new

##### Workstation Mode (Windows Pro & Enterprise) — One PC, Two Completely Isolated Worlds

Share one Windows PC without ever fighting over the screen, keyboard, mouse, or clipboard. **Workstation Mode** runs approved desktop applications — or an opt-in full isolated child desktop — inside a background Windows child session streamed over a dedicated mutual **TLS 1.3** transport (`rubylight-work/1`), leaving local fullscreen gaming at the physical desk completely undisturbed. Verified on **Windows 11 Pro** in release builds: live H.264 `1280×720` video, pinned keyboard and pointer input, bidirectional clipboard, detach and resume across generations, **Emergency disconnect in `6.2 ms`**, and **`0` console focus or input events across `8,940` samples**.

- **Guided Console setup with atomic hot-start (zero service restart):** Configure Workstation Mode step by step under **Workstations → Setup** in the Web Console, complete with automated Windows readiness checks, safe one-click repairs, dedicated TCP port configuration (default `55421`), up to **32 approved local executables**, up to **32 shared folders**, optional isolated audio playback, optional isolated virtual microphone, and optional Full desktop presentation. Saving applies atomically with ACL verification and **hot-starts the Workstation runtime live without restarting the Rubylight service** — and shared-folder edits take effect immediately without interrupting active sessions.
- **Multi-window apps, Full desktop switching & native `PT_PEN` stylus input:** Launch multiple approved apps simultaneously, switch cleanly between individual windows, or switch into **Full desktop** presentation with explicit viewer consent. Drive apps naturally with keyboard, mouse, smooth scroll wheel, and **native Windows `PT_PEN` stylus input** (full pressure, tilt, barrel button, and eraser support), dynamically resize, rescale DPI, or rotate the virtual panel on the fly, and open a limited-user terminal when permitted.
- **Isolated app audio & private isolated virtual microphone:** Stream child-session application audio independently from local desk audio. When **Isolated microphone** is enabled in setup and a controller device has **Microphone** permission, its voice feeds a private virtual capture endpoint inside the limited owner helper — **the PC's physical microphone is never opened**.
- **Bidirectional clipboard & resumable SHA-256 shared folders:** Exchange text, images, and explicit single-file clipboard offers in both directions (separately permission-gated). Browse configured shared folders, resume interrupted transfers automatically, **cancel individual active or paused transfers without disconnecting**, and verify every completed transfer end to end with **SHA-256** integrity checks.
- **Granular zero-by-default permissions, Watch, Continue here & Emergency disconnect:** Pairing a device for gaming grants **zero** Workstation access. Grant View, Control, Terminal, clipboard-in/clipboard-out, Files, Audio playback, Microphone, Notifications, Internet access, and Local approval independently per device. Invite any paired viewer by name (**Watch** within one minute), hand control smoothly to another permitted device with **Continue here**, **Detach & Resume** later with your open apps still running, or hit **Emergency disconnect** locally at the PC to terminate active sessions instantly.
- **Workstations management console & resource profiles:** Monitor live PC readiness, recent activity, active viewers, PID + start-time verified workstation-scoped processes, idle auto-policies, and one-click host resource profiles (**Balanced**, **Protect local gaming**, **Workstation priority**, and **Custom**), paired with the new **`Workstation` stream preset** tuned for razor-sharp text and steady desktop pacing.
- **Standalone isolated browser `/work/` client (`:47991/work/`):** Share scoped viewer links or locally approved browser controller sessions on a separate public HTTPS listener (`:47991/work/`) using **single-use expiring invite codes** — strictly isolated from Web Console cookies, `/play/`, and `/guest/`. Features live video, Opus audio playback, keyboard/pointer/scroll input, bidirectional text/image/file clipboard, resumable shared-folder transfers, live display sizing, desktop presentation consent, a built-in **Diagnostics** drawer, and **instant WebSocket cutoff on revocation**.
- **Full Nightjar Desktop & Android support + fail-closed background games:** Switch effortlessly between **Games** and **Work** per PC in Nightjar Desktop and Android (Nightjar remembers your last tab without auto-starting streams). Workstation is also now the default background game mode — if Windows isolation checks ever fail, the app stays closed rather than silently leaking onto your local console desktop.
- **Honest 8.0 scope limits:** Workstation Mode supports **1 virtual monitor** in 8.0.0. Session-isolated security-key forwarding (**WebAuthn / FIDO2**) ships with its protocol and UI plumbing ready, but host capability advertisement intentionally remains disabled pending verification with a physically connected hardware security key.

##### MCP Computer Use (`rubylight-mcp`) — Safe AI Agent Control Where Humans Always Win

Let MCP-compatible AI assistants (Claude, Codex, Cursor, T3 Code, Antigravity, and any Model Context Protocol client) see and operate a streamed desktop through the brand-new standalone **`rubylight-mcp`** server (`rust/mcp`) — engineered from day one around **zero bloat** and **human-always-wins safety guardrails**.

- **Standalone binary, zero dependency bloat:** `rubylight-mcp` runs as its own isolated executable with **zero `rmcp` dependency** in Rubylight Host or Nightjar Desktop. Default stdio mode exposes 9 core `computer-use` tools (and supports strictly loopback `127.0.0.1` Streamable HTTP with constant-time Bearer, `Host`, and `Origin` checks).
- **Off by default, explicit local Approve / Deny & 1-click Setup Card:** Disabled by default in Settings. Turning on **Settings → Advanced → MCP computer use** unlocks the live **MCP Setup Card** (`Bridge ready` status, copyable 1-click JSON client config, `rubylight-mcp --doctor` command, and live global hotkey registration indicator). Every incoming agent session requires explicit local **Approve / Deny** confirmation before a single input event is accepted.
- **Zero-blur AI Agent Active Perimeter HUD & live 5-action mini-feed:** Whenever an AI agent holds a lease, an unmistakable zero-blur **teal `AI AGENT ACTIVE`** perimeter border frames the session across the **Web Console**, **Nightjar Desktop**, and **Nightjar Android** — complete with an expandable **live 5-action redacted mini-feed** showing the last five actions in real time.
- **Instant Windows Raw Input physical takeover & `Ctrl+Alt+Esc` kill switch:** Touch your physical mouse or keyboard and process-wide Windows Raw Input **immediately preempts the agent**, releases every held key and mouse button, flips the perimeter border to **amber `AI AGENT PAUSED`**, and engages a configurable cooldown (default **`5000 ms`**). Press global **`Ctrl+Alt+Esc`** anywhere — or click the standalone Web Console **Pause / Take over** controls (available even when Work is idle!) — to trigger the panic kill switch, which can only be cleared manually from local UI.
- **Verified Spectator virtual display isolation, rate limiting & redacted audit logs:** Hardware-verified **Spectator virtual display** isolation keeps agent activity off your primary monitor. Actions are rate-limited (`10 actions/s` default), held-key watchdogs prevent stuck modifiers, and clipboard payloads are automatically redacted (`<redacted N bytes>`) in the bounded audit feed.
- **Opt-in `--dev` isolated E2E testing profile:** Pass `--dev` during isolated QA to expose diagnostic automation tools (`dev_process`, `dev_telemetry`, `dev_logs`, `dev_config`, `dev_fault_inject`, `dev_watchdogs`, `dev_wait_for_state`, `dev_assert_frame`) strictly outside default production mode.

##### Instant Multi-Monitor Switching, In-Stream DVR Clips & Live Privacy Curtain

- **Instant Multi-Monitor Switching & Interactive Display Topology Preview:** Jump between active physical and virtual host monitors live mid-stream directly from the **Control Center** on Nightjar Desktop and Android (or press `Ctrl+Alt+Shift+F1`–`F12`), powered by the additive `/api/native/v1/displays` endpoint. In Console Settings and Displays, the new interactive **Display Topology Preview** lets you visually inspect and arrange physical and virtual monitors, verify golden saved layouts, and preview cursor-isolation and physical-monitor behavior in real time.
- **Instant In-Stream Replay / DVR Clips & Screenshots:** Save zero-re-encode **Instant Replay** MP4 highlights and crisp local or host screenshots right from the middle of a stream via `/api/native/v1/dvr/*`. Browse, download with live progress and cancellation, delete, and share your captured replays seamlessly from the Web Console **Clips** page, Nightjar Desktop, and Nightjar Android's dedicated **`DvrClipsActivity`** browser.
- **Live Privacy Curtain (Blank & Poster Mode):** Keep your physical monitors private in a shared room while streaming remotely. Toggle **Blank** or **Poster** coverage directly from the Web Console Home stage or Nightjar Desktop and Android's Control Center (`/api/native/v1/privacy-curtain`) with confirmed active-coverage verification, clear failure diagnostics if Windows blocks overlay coverage, and immediate one-click retry.

##### Blanket Defaults, Live Visual Previews, Fluid Studio UI & Quiet Defaults

- **Blanket host defaults & effortless override studio:** Settings now opens straight onto **Blanket host defaults** — **8 everyday controls across 5 crystal-clear groups** that apply globally unless explicitly overridden. Per-PC overrides, per-game overrides, manual encoder tuning, and ROM profiles stay cleanly tucked behind secondary disclosures with transparent inheritance summaries, one-click reset to inherited defaults, and instant full-catalog search across all **15 languages** — while preserving every single existing user setting and upgrade migration.
- **Live Visual Settings Previews:** Stop guessing what video sliders do. Real-time interactive visual previews for **HDR** (split-loupe + live tone curve), **Frame Pacing** (calibrated oscilloscope & motion runway), **Upscaling** (optical micro-detail split-lens), and **Display Layout** now run live across Nightjar Desktop and Web Console Settings.
- **Fluid unified opaque flat Studio UI:** Home, Games, Devices, Workstations, Clips, Sessions, and Settings now speak one cohesive Studio design language — crisp opaque neutral surfaces, hairline dividers, zero backdrop blur, and subtle **`160–200 ms` eased transitions** that strictly honor `prefers-reduced-motion`. **Home** elevates live telemetry sparklines, readiness, active sessions, and a ruby resume bookmark; **Games** pairs cover-lit cards with launcher filters, sorting, and inline override badges; **Devices** streamlines QR/PIN pairing and plain-English Approve/Decline access controls. Flagship Rubylight and Nightjar READMEs and interactive demo media have also been refreshed end to end for 8.0.
- **Zero-Nagware Quiet Defaults:** Noisy mid-stream diagnostic popups and stutter nags — including *"Why did my stream stutter?"* interruptions and **Phone performance hints** — are now **disabled by default**. Enjoy an uninterrupted stream out of the box while keeping full on-demand diagnostics, telemetry overlays, and Stream Doctor ready whenever you ask for them.

##### Built-in Desktop Virtual Keyboard, Radial Action Wheel, Quick Sync, Wi-Fi Keep-Awake & Ecosystem Upgrades

- **Built-in Desktop Virtual Keyboard:** Nightjar Desktop now ships an integrated tactile on-screen PC virtual keyboard supporting gamepad, pointer, and touch input — complete with 6-row (`Esc`, `F1`–`F12`, navigation cluster) and Compact layouts, sticky/locked modifiers, full visibility on **Linux `--kms` overlay planes**, unified overlay capture restoration, and **instant automatic dismissal with first-key pass-through** the moment you start typing on a physical keyboard.
- **8-Sector Radial Action Wheel:** Hold **Start** on a controller in Nightjar Desktop (matching Android) to flick instantaneously through **Control Center**, **Mouse**, **Keyboard**, **Stats**, **Screenshot**, **Save clip**, **Mute mic**, and cancelable **Disconnect** with zero blur.
- **Complete Neural Rendering removal & safe legacy cleanup migration:** Neural Rendering has been cleanly removed from the host, Web Console, Native API, and Nightjar. On upgrade, an automatic, **handle-verified legacy cleanup migration** safely removes leftover files and restores original game configs without interrupting upgrades or breaking existing `apps.json` libraries.
- **Intel Quick Sync codec detection:** Rubylight now probes your Intel graphics driver's hardware encode capabilities for multi-GPU PCs, allowing explicit Intel GPU selection when desired while automatic selection preserves existing AMD Radeon and NVIDIA preference.
- **Bidirectional Keep Wi-Fi Awake on by default:** Combines 2 ms host downlink gap-fill (`RLKA` keep-awake datagrams) with tiny 4 ms client uplink keep-awake packets on the video socket for Wi-Fi streams to Rubylight 8.0+ hosts — keeping aggressive mobile Wi-Fi power savers from batching frames into micro-stutters. Automatically stays off on wired connections and unsupported hosts, and remains configurable in Settings.
- **Apple Silicon Native Metal PyroWave GPU Decoder (#301, #314):** Nightjar for Mac release builds now include the native Metal PyroWave GPU decoder on Apple Silicon, keeping PyroWave video entirely on the GPU from decode through display (CPU remains the default). Thanks to **Karan Misra** (@kidoman, #301). Thanks to **Karan Misra** (@kidoman, #314).
- **iPhone Duo support (#306):** Nightjar iOS builds now target the **iOS 27.1 SDK** so Nightjar fills the open inner display and supports half-open layouts while preserving full iOS 16.0 compatibility.
- **Quiet community support:** Added unobtrusive [`buymeacoffee.com/RamazanKara`](https://buymeacoffee.com/RamazanKara) links across GitHub, documentation, the website, and software for anyone who would like to support ongoing development.

---

#### Massive Two-Round Performance & Profiling Overhaul (`--release`)

Before locking 8.0.0, we ran a dedicated **two-round CPU, memory, SIMD, and lock-contention profiling campaign** across the Windows host, Web Console, shared protocol crates, Nightjar Desktop, and Nightjar Android. Every number below is a verified `--release` microbenchmark measurement:

##### Host Capture, Video, Encoding, Pacing, Audio, MCP & Web Console

| Subsystem / Hot Path | Verified `--release` Speedup | Key Win |
| --- | --- | --- |
| **Web Console hot loops** | **4.1× – 88.6× faster** | Tightened reactive UI/telemetry hot loops + virtualized log scrolling (#318) |
| **Host Couch Menu rendering** | **33× – 39× faster** | Dramatically slashed CPU rasterization time on every live menu redraw |
| **Frame Warp `mask::shape` / `Mesh::build_lens`** | **37.4× / 4.95× faster** | Eliminated redundant trig & allocation work in warp geometry generation |
| **MCP `pixel_diff` & 4K blank/diff checks** | **24.7×** (`pixel_diff`), **11.6×** (4K blank), **3.3×** (4K diff) | Vectorized frame-change screening for near-zero capture overhead |
| **MCP JPEG Q85 encoding & SHA-256** | **14.0×** (JPEG Q85) / **6.3×** (SHA-256) | **30% smaller JPEG payloads** alongside faster vision frame hashing |
| **H.264 / HEVC RBSP parsing** | **8.4× / 3.5× faster** | Fast-path emulation-prevention scanning on encoded bitstreams |
| **Scene-change detection & motion estimation** | **7.5× / 6.2× faster** | Leaner pixel-block analysis on the host encode decision path |
| **`WireBudget::encoder_kbps`** | **4.9× – 8.7× faster** | **Bit-exact** across all 14 `abr_sim` baselines |
| **`switch2` input translation** | **4.4× – 6.7× faster** | Exact integer stick math verified across all 65,536 `i16` values |
| **Pacing (`source_phase` / `cadence` / `congestion`)** | **2.2×–5.9×** / **2.0×–3.9×** / **1.7×–3.4× faster** | Lower jitter and faster per-frame timing decisions at 120–480 Hz |
| **Host GF16 FEC (1 MiB slab)** | **2.8× faster** | Faster Reed-Solomon parity generation for high-bitrate 4K120 streams |
| **Library reconciliation & config parsing** | **2.1× faster** (**-76% allocs**) / **-60% allocs** | Snappier startup, library syncs, and override resolution |
| **Binaural & Night Mode audio DSP** | **1.9× – 2.1× faster** (**-80% CPU instructions**) | Massively lighter spatial and dynamic-range processing |
| **Audio `Resampler` & `PartyMixer`** | **1.6× faster** | Cleaner multi-stream & Party Audio mixing headroom |
| **PyroWave framing & FEC** | **1.6× – 1.9× faster** (**0 heap allocations**) | Zero-allocation packetization on ultra-low-latency wavelet frames |

##### Nightjar Desktop, Shared Protocol & Media

| Subsystem / Hot Path | Verified `--release` Speedup | Key Win |
| --- | --- | --- |
| **Native HEVC / H.264 200 KB NAL parser** | **49.0× / 45.3× faster** (`198 µs → 4.0 µs`) | Sub-5-microsecond bitstream NAL framing on 4K keyframes |
| **`ReplayWindow` packet deduplication** | **20.0× faster** | Ultra-fast O(1) bitset sliding-window packet validation |
| **DualSense Bluetooth CRC & report building** | **7.5× / 6.6× faster** | Snappier wireless haptics, trigger, and controller speaker output |
| **1000 Hz `PadActivity` & Work volatile zeroize** | **7.4×** / **7.2× faster** (`63 GB/s`) | Zero-stall high-polling input and instantaneous `63 GB/s` teardown wipes |
| **Client GF16 FEC (AVX-512 / AVX2 GFNI)** | **6.7× faster** (`4.74 GB/s`) | Blistering SIMD packet recovery at `4.74 GB/s` throughput |
| **`DrawTime` pacer, Work audio drain & stereo downmix** | **6.0×** / **5.9×** / **4.0× faster** | Tighter frame scheduling and lower client audio thread wake cost |
| **Internet Play reliable stream** | **3.2× – 4.7× faster** | Higher throughput and steadier remote relay/WAN transport |
| **Workstation `work_video` & wire framing** | **2.8× faster** (`work_video`) | Plus single-allocation in-place framing across `work_audio`, `work_input`, `work_files`, `work_clipboard`, and `work_webauthn` while preserving `ChaCha20Poly1305` for guaranteed `ZeroizeOnDrop` |
| **Desktop UI hot paths** | **1.64×** (Radial Wheel), **1.62×** (`PresentClock`), **1.39×** (Settings Previews), **1.21×** (PC Keyboard) | Smoother overlay composition and instant interactive studio feedback |

##### Nightjar Android (Rust JNI, AAudio C++, 1000 Hz Java Hot Path)

| Subsystem / Hot Path | Verified `--release` Speedup | Key Win |
| --- | --- | --- |
| **Android `frame_warp::pack_r8`** | **18.1× faster** | Zero per-update heap allocations on the Frame Warp texture path |
| **1000 Hz Android Java gamepad hot path** | **9.8× faster** (**0 B/op GC allocations**) | Eliminates GC stutter at 1000 Hz polling (+ **0 B/op** DualSense mic/packet path) |
| **Echo-canceller reference downmix** | **5.65× faster** | Lighter real-time voice-chat echo reference conditioning |
| **AAudio fade & lock-free ring hot path** | **3.27× faster** | **-73% ARM64 `ldar`** barriers and **-100% CAS** loops on audio callbacks |
| **`pcm_s24le` audio conversion** | **1.98× faster** | Faster 24-bit PCM sample packing on Hi-Res streams |

---

#### Fixes

##### Host Pacing & Motion Consistency
- **On-Arrival frame selection & high-refresh motion consistency (#144, #291):** Fixed On-Arrival frame-selection and motion-consistency regressions on high-refresh and frame-capped setups (such as 480 Hz / 120 Hz displays running 60 fps RTSS-capped games). On displays running at least 2× the stream rate, **On arrival** pacing now gives a game frame one extra refresh to arrive before sending a standalone cursor update so cursor-only updates no longer steal game-frame pacing credit (#291).
- **Cursor hold below stream rate:** When a game renders below the configured stream rate, Rubylight now holds cursor-only updates whenever sending them would push back the next expected game frame — while letting a fresh game picture interrupt the wait immediately.
- **Static screen refresh rate default (`minimum_fps_target`):** Leaving **Static screen refresh rate** empty or `0` now cleanly defaults to the client's stream rate on fixed-refresh displays while keeping a 20 fps keepalive floor on VRR streams so sub-rate games are never interleaved with duplicate repeats.

##### Drivers, Windows Service, GPU & App Library
- **Virtual gamepad stability & shutdown safety (#310):** Fixed `WUDFHost.exe` heap corruption (`0xc0000374`) on Windows 10 and Windows 11 23H2 triggered when applications send oversized HID feature or input requests to virtual PlayStation or Steam controllers, and guarded active VHF submissions against driver shutdown races (#310).
- **Keyboard preservation across in-place driver updates (#269):** Pre-checks parent PnP state and waits for confirmed driver readiness before removing legacy gamepad drivers during in-place updates, preventing keyboard input loss during upgrades (#269).
- **AMD GPU priority & RTX Video surface flush (#315):** Restricted high GPU priority scheduling cleanly to AMD Radeon GPUs and flushed RTX Video surfaces properly to eliminate non-HDR flicker and unnecessary GPU load spikes (#315).
- **Uninstalled game library reconciliation (#319):** Library reconciliation now cleanly detects and reconciles uninstalled games without leaving stale broken entries behind (#319).
- **Updated Windows service (`butterpollo-service.exe` `v1.0.17`):** Ships a hardened `v1.0.17` Windows service with early stop-signal guards in `driver_watch`, major `supervisor` lifecycle reliability improvements, and task hardening.

##### Host Audio & Text-Field Notices
- **Disabled virtual audio sinks & transactional rollback (#322):** Safely re-enables a disabled virtual audio sink when host speakers are unchecked, backed by transactional recovery-journal rollback so previously disabled audio endpoints are restored cleanly on disconnect (#322).
- **7.1 surround speaker layout & `FULL_RANGE_SPEAKERS` (#299):** Matches the virtual audio sink's Windows speaker layout and `FULL_RANGE_SPEAKERS` flags to the negotiated surround format and guards E-AC3 channel limits so 7.1 surround streams cleanly (#299).
- **Virtual-sink audio across reconnects (#226):** Preserves virtual audio sink routing reliably across rapid stream disconnects and reconnects without dropping audio (#226).
- **Text-field notices (#308):** Accurately reports cursor/caret field position and editable search comboboxes while continuing to reject read-only dropdowns (#308).

##### Web Console
- **Virtualized log scrolling (#318):** The Web Console log viewer now renders only the lines in the viewport for silky-smooth scrolling even on huge host logs. Thanks to **Andrea Cappuccio** (@hood, #318).

---

#### Nightjar 8.0.0 Highlights (Released Alongside Rubylight 8.0.0)

- **Workstation Mode on Desktop & Android:** Dedicated **Games** / **Work** tabs per PC (remembered without auto-starting), 6-tab Work hub (Overview, Applications, Displays, Devices, Files, Performance), multi-window SDL3 surfaces (H.264/HEVC/AV1) and Android freeform windows, native `PT_PEN` pressure/tilt/barrel/eraser support, isolated app audio & forwarded microphone, bidirectional clipboard text/image/file offers, resumable SHA-256 shared-folder transfers with per-transfer cancellation, dynamic display scale/DPI/rotation, saved workspace layouts, live AI Agent Active HUD, and always-local **`Ctrl+Alt+Shift+R`** input release on Desktop.
- **Built-in Desktop Virtual Keyboard & 8-Sector Radial Action Wheel:** Full 6-row & Compact on-screen virtual keyboard with gamepad/pointer/touch control, Linux `--kms` overlay-plane visibility, automatic dismissal with first-key pass-through on physical keyboard input, and an instant hold-Start 8-sector Radial Action Wheel.
- **Live Control Center 8.0 & Visual Settings Previews:** Mid-stream **Multi-Monitor Switcher**, **Live Privacy Curtain (Blank & Poster)**, **Instant Replay DVR Clips & Screenshots** (`DvrClipsActivity` on Android + Desktop), **Blanket defaults** across all 15 languages, real-time HDR / Frame Pacing / Upscaling / Display Layout visual previews, Home ruby resume bookmark, quiet zero-nagware defaults, and bidirectional **Keep Wi-Fi awake** on by default.
- **Apple Silicon Native Metal PyroWave GPU Decoder (#301, #314):** Ships native GPU-decoded Metal PyroWave in Nightjar for Mac release builds (CPU remains default). Thanks to **Karan Misra** (@kidoman, #301). Thanks to **Karan Misra** (@kidoman, #314).
- **iPhone Duo Support (#306):** Built with the iOS 27.1 SDK to fill the open inner display and support half-open layouts while preserving iOS 16.0 compatibility.
- **Windows 10-bit SDR & Optimus Washout Fix (#313, nightjar#403):** Avoids scRGB swapchain desktop washout for 10-bit SDR streams on Windows SDR and Optimus hybrid displays. Thanks to **Mayank Vijay Kumar** (@mayankvijay123, #313).
- **Play & Quit Game for Another Device's Running Game (#317, #316):** Offers **Play** instead of a refused Resume and a working **Quit game** when another device left a game or Desktop running. Thanks to **Ben Clarke** (@bclarke123, #317).
- **SDL Audio Output-Switch Deadlock Fix (#312):** Switching headphones, docks, or monitor speakers mid-stream no longer cuts audio or freezes Nightjar Desktop on exit. Thanks to **Jason Tsorlinis** (@jtsorlinis, #312).
- **Linux `--kms` GPU-First Overlay & Adaptive Vblank Deferral (nightjar#419, nightjar#412):** Added a 3-tier GPU-first KMS overlay compositor fixing the Control Center 60→2 FPS drop (nightjar#419), and deferred fixed-refresh blocking KMS commits to a short adaptive margin before vblank (with sustained-queue hysteresis and clean non-VRR fallback) to slash standing 1-frame queue latency (nightjar#412).
- **Linux Steam Controller (2026) Packaging, Mappings & Menu Trackpad Navigation (nightjar#395, nightjar#417, nightjar#418):** `.deb` and `.rpm` packages now install `70-nightjar-steam-controller.rules` out of the box for USB, BLE, and wireless puck access, paired with corrected button mappings (nightjar#417), full trackpad cursor and click navigation across Nightjar menus and overlays (nightjar#418), and clean disconnect/touch-release handling (nightjar#395).
- **Full Chroma 4:4:4 & macOS MetalFX Fullscreen Fixes (nightjar#325, nightjar#420):** Fixed packed 4:4:4 decoder handling and verified Level 2.1 non-lossless HEVC/AV1 paths (nightjar#325), and fixed macOS fullscreen MetalFX output sizing and audio stutter (nightjar#420).
- **Android Cursor, Vulkan Front Buffers, GameSir G7 Pro 8K, TV PIN & Unlocked FPS Pacing (#222, nightjar#35, nightjar#379, nightjar#399, nightjar#421):**
  - Fixed `LocalCursorView` translation clipping against `SurfaceView`'s transparent region so locally drawn pointers stay visible under Direct Driver Push (#222).
  - Requests uncompressed Vulkan front-buffer swapchain images via `VK_EXT_image_compression_control_swapchain` when supported, with a one-time driver compression warning localized across all 15 languages (nightjar#399).
  - Added the **GameSir G7 Pro 8K** (`3537:10B8`) USB device filter so Android remembers *"Always allow"* USB permissions (nightjar#421).
  - Added **Android TV PIN row quick-entry** localized across all 15 languages (nightjar#35).
  - Added adaptive **`HostFrameClock`** frame-time pacing for **Unlocked FPS** on Android < 16 and 90 Hz Android TVs (nightjar#379), alongside fixed-refresh held-turn protection and echoed decoder timestamp filtering.

<details><summary>Under the hood</summary>

- **Workstation transport, media pacing & isolation architecture:** Dedicated `rubylight-work/1` mutual TLS 1.3 ALPN (pinned certificates, session resumption and 0-RTT disabled), `RWVD` v1 host-to-client video datagram framing (`2.8×` faster framing/conversion), `RWIP` v1 keyboard/pointer/wheel/native `PT_PEN` input framing, `RWFT` v1 authenticated resumable file transfers with `RWFC` per-transfer cancellation (`file_cancel`), SHA-256 verification and handle-based Windows path containment, and `RWWA` v1 WebAuthn/FIDO2 dynamic virtual channel plumbing (host advertisement intentionally disabled pending physical security-key verification). The five Workstation wire channels (`work_audio`, `work_input`, `work_files`, `work_clipboard`, and `work_webauthn`) land single-allocation in-place framing while strictly preserving `ChaCha20Poly1305` for guaranteed `ZeroizeOnDrop` secret erasure. Dedicated helper playback and microphone pipes isolate 5 ms audio blocks with high-resolution Windows waitable timers and PI-driven PPM audio drift trimming; the isolated microphone redirects `mstscax`'s delayed WINMM capture imports inside the limited owner helper to a private PCM queue with zero path to any physical microphone. Includes additive `/api/native/v1/workstation/*`, `/api/native/v1/displays`, `/api/native/v1/dvr/*`, and `/api/native/v1/privacy-curtain` endpoints, atomic ACL-verified hot-start provisioning, `IMsRdpClient9::UpdateSessionDisplaySettings` single-panel sizing/DPI/orientation, `RecoveryJournalV2` unwind checks, bounded `WTSDown` teardown confirmation, and an isolated standalone `/work/` browser bundle.
- **MCP Computer Use & Spectator display architecture:** Standalone `rust/mcp` (`rubylight-mcp`) binary keeping `rmcp` completely outside Rubylight Host and Nightjar binaries; shared zero-dep `rubylight_native_api::mcp_ipc` wire types and `AgentGuard` safety core (default-off, Approve/Deny gating, process-wide Windows Raw Input HITL preemption + cooldown, `Ctrl+Alt+Esc` panic kill switch, stuck-key watchdog, rate limiter, redacted bounded audit log); per-owner isolated Spectator virtual displays with 8192 px dead-zone stride; lock-free `Stats::mcp_snapshot`; and strictly opt-in `--dev` isolated E2E diagnostic tools.
- **Neural Rendering cleanup, settings catalog & codebase hygiene:** Completely removed Neural Rendering from host, Web Console, Native API, and Nightjar with handle-verified legacy file/config cleanup on upgrade while keeping retired `apps.json` and setting keys migration-safe; deduplicated ~1,670 LOC across shared GPU/video pipelines; tightened `tokio` feature sets; extracted shared `no_std` filename safety into `rubylight-protocol`; and enforced bidirectional Nightjar settings symmetry and full 15-locale completeness checks.
- **Windows service (`butterpollo-service.exe` `v1.0.17`), security & dependency hardening:** Updated `butterpollo-service.exe` to **`v1.0.17`** with `driver_watch` stop-signal guards, `supervisor` lifecycle hardening, and task robustness. Hardened `POST /api/password` PBKDF2 verification with throttling (`429`), tightened `origin_allowed` and `/work/` `Host` authority validation against DNS rebinding, and eliminated dual-lock API token comparisons via `Arc<CompiledTokens>`. Upgraded `vite` (`7.3.8`, **0 npm audit vulnerabilities**), `rollup` (`^4.59.0`), GitHub Pages Actions (`node24`), and core TLS, async, and parser crates; updated `retry-apple-runner.yml` for `xcode-*` runners; and pinned `ic_home_nightjar.xml` to LF.
- **Release-build host validation (Windows 11 Pro):** Verified **13/13** isolated E2E streaming cases (1080p60 H.264/HEVC/AV1 at `60.000` / `60.000` / `59.998 fps`, 1440p120 HEVC at `119.993 fps` with `8.83 ms` arrival p99, HDR HEVC/AV1, and PyroWave 4:4:4; `10,700` decoded frames with continuous audio and zero encoder stalls or hangs), **8/8** protocol checks, **68/68** short-soak cases (`26` reconnects, `1.151 s` median), and live Workstation isolation (H.264 `1280×720`, `6.2 ms` emergency disconnect, `0` console focus/input events across `8,940` samples).

</details>

## New in 7.9.6

Rubylight 7.9.6 isolates the virtual gamepad driver so controller crashes recover cleanly in seconds, guards AMD Direct Capture against 10-bit SDR misclassification, stops redundant virtual-display cursor frames from displacing game updates, and adds opt-in Wi-Fi keep-awake support for Nightjar clients on aggressive power-saving radios.

#### What's new

- **Keep Wi-Fi awake for aggressive power-saving radios.** When a compatible Wi-Fi client opts in (at stream start or live via Stream Doctor), the host sends tiny 4-byte keep-awake packets during quiet gaps longer than 2 ms on the video socket so radio power saving does not batch frames into stutters. Off by default, with zero impact on wired streams or stock Moonlight clients.

#### Fixes

- **Virtual gamepad stability and faster crash recovery (#310).** Rubylight Virtual Gamepad now runs in its own isolated `WUDFHost.exe` process and recovers cleanly from driver restarts and reconnects within seconds instead of stalling.
- **Virtual display cursor pacing (#291).** Repeated notifications for an unchanged pointer or SDR cursor white-level updates on a Rubylight virtual display no longer emit duplicate desktop pictures that can displace a game frame.
- **AMD Direct Capture 10-bit SDR guard.** AMD Direct Capture no longer misclassifies 10-bit SDR (`R10G10B10A2_UNORM`) surfaces on non-HDR displays as HDR10 PQ, falling back cleanly to Windows Graphics Capture with a visible notice instead of tinting the stream or looping.

<details><summary>Under the hood</summary>

- Isolated the UMDF2 virtual gamepad into its own `WUDFHost.exe`, closed a double-free on late `VhfCreate` failures, dropped stale sibling HID handles, and classified `ERROR_DRIVER_PROCESS_TERMINATED` (`0x8007050B`) as a lost driver for immediate PnP recovery (#310).
- Advertised `WifiKeepAwakeVersion=1` and `a=x-rl-video.wifiKeepAwake:1` for gap-only `RLKA` keep-awake datagrams controlled via Stream Doctor's `wifi_keep_awake` remedy.
- Refreshed DXGI display color state on AMD Direct Capture surface-format transitions without locking the watcher per frame, and tracked the active rejected display across stream, primary-display, fullscreen, and stall recovery.

</details>

## New in 7.9.5

Rubylight 7.9.5 keeps game frames in step with your display when you change refresh rates or move the mouse in a frame-capped game. Streams also recover more reliably after packet loss or a network switch.

#### Fixes

**Display and capture**

- **Display Phase Lock** resets when the display or refresh rate changes and checks whether variable refresh is active before adjusting frame timing.
- **On arrival** gives a new game frame priority over a cursor update in capped games. Moving the mouse no longer displaces a desktop frame waiting for the encoder (#291).
- **Direct Driver Push** updates cursor visibility even on a still desktop when a client changes cursor mode or disconnects (#222).
- **NVIDIA** streams avoid unnecessary encoder restarts during brief stalls while the GPU prepares a frame (#267).

**Network and recovery**

- Switching networks clears the previous connection’s limits. Delayed loss reports from that connection no longer cut the new bitrate.
- Adaptive bitrate recovers after a lasting change in latency and handles short bursts of loss more smoothly. A single repaired packet no longer keeps wired streams at a slower pace indefinitely.
- Clients with small receive buffers get smaller recovery frames to reduce packet bursts. The host log shows the pacing limit.

**Input and controllers**

- **Steam Controller (2026)** under Automatic controller selection now connects as a Steam Controller while Steam is running instead of attaching as a Steam Deck, and suppresses unchanged controller reports so trackpad releases no longer fling the cursor (nightjar#395).

<details><summary>Under the hood</summary>

- Phase adjustments avoid overshooting by a full frame or claiming a Windows Graphics Capture frame too early.
- The host waits for the oldest pending NVIDIA conversion before restarting a stalled encoder.
- Error correction counts distinct lost frames, excludes frames the host stopped sending and follows frame rate changes. Bitrate and recovery budgets include packet headers and parity.
- Fresh loss can reapply a wired connection’s previous pacing limit. Wireless pacing recovers as delivery stabilizes.

</details>

## New in 7.9.4

**Another big end-to-end latency win across both host and client.** Rubylight 7.9.4 keeps AMD AMF and NVIDIA NVENC encoder output flowing straight through capture waits with 4× fewer long frame gaps at 4K120, adds single-pass **High refresh mode** for 120+ fps NVENC HEVC and AV1, stops shared virtual displays from dropping down to WGC, and pairs with **Nightjar 7.9.4**'s biggest client-side latency and display upgrade yet (Android Vulkan front-buffer rendering & ARR fixed-refresh pacing, Linux Vulkan default & native Vulkan Video AV1, 250 Hz desktop controller mouse, Apple ProMotion live rate tracking, leaner Windows/Apple decode paths, and per-display 3D LUT `.cube` color calibration).

#### What's new

- **Non-stop AMF & NVENC output during capture waits + sharper packetization.** AMD AMF sliced HEVC keyframes and scene-cut IDR resubmissions stay armed in the output wait instead of pausing for the next capture—cutting requested keyframe claim-to-last-packet latency from `12.31 ms` to `9.74 ms`, request-to-arrival from `16.68 ms` to `13.69 ms`, request-to-decode completion from `21.48 ms` to `18.33 ms`, and slashing arrival gaps over `12.5 ms` by **4×** (`46 → 11`) in 4K120 HEVC @ 100 Mbps VRR release tests (with steady 4K120 AV1 hitting `5.45 ms` median / `5.90 ms` p99 capture-to-last-packet and zero long gaps). Busy post-completion NVENC output locks fall back cleanly to polling instead of stalling, and parallel packet/FEC/encryption workers close jobs the instant all chunks are claimed (trimming delayed-worker slab packetize time from `73.52 → 58.42 µs` at 128 shards and `333.84 → 304.77 µs` at 576 shards in release probes).
- **NVIDIA NVENC High refresh mode for 120+ fps.** Pushing 120 fps, 119.88 fps, or higher on HEVC or AV1? Enable **All settings → Picture → NVIDIA NVENC → High refresh mode** for single-pass encoding that cuts encoder load and tightens frame times when two-pass encoding is the bottleneck. Starts off and can be toggled per app or per device.
- **Direct frame-push capture on shared virtual displays.** Multi-device streams sharing a virtual display (**Shared across devices** or **Stream here too** on a running game) now reuse the virtual display driver's direct frame-push capture when capture settings are compatible instead of falling back to Windows Graphics Capture (WGC).

#### Fixes

- **Per-device virtual displays for Desktop (#297).** With **Virtual display** set to **Automatic (per device)** or **One per device**, connecting a second paired device to **Desktop** (including via **Stream here too**) now gives that device its own virtual display instead of attaching it to the first device's virtual display, while guests joining Desktop and devices joining a running game continue sharing the active display.
- **RTSS frame limiter waits for Windows sign-in (#294).** Streams launched from the Windows sign-in screen before a user session is active no longer fail RTSS initialization with `0x800703F0` or leave the session uncapped with a stale error in **Maintenance → Frame limiter**. Rubylight now defers starting RTSS until sign-in, attaches automatically (or starts RTSS after a short settle window), applies the active frame limit, and clears stale limiter errors without a service restart.

<details><summary>Under the hood</summary>

- Rearmed the host video loop's encoder output wait in `rust/host/stream/src/stream/video/run.rs` and `rust/windows/graphics/src/amf/output.rs` whenever AMF makes progress across joined HEVC slices or scene-cut IDR resubmissions while preserving the idle sleep path on an empty queue.
- Added a bounded polling fallback in `rust/windows/graphics/src/nvenc/output.rs` when `nvEncLockBitstream` stays busy after completion signaling, and wired single-pass HEVC/AV1 `high_refresh_mode` through NVENC session setup, config schema, web console, and all 22 host locales.
- Closed parallel `PacketPool` jobs (`rust/core/media-policy/src/packet/parallel.rs`) as soon as the final chunk is claimed so the caller waits only for workers that actually acquired a job reference, avoiding tail stalls on late worker wakeups.
- Scoped per-device Desktop virtual display routing, hardened retained display reuse and shared monitor-switch ownership, and enabled shared direct `idd-push` frame capture across compatible multi-session virtual display clients (`d2a7a3a70d`, `beb288ba3c`).
- Classified missing-user `WTSQueryUserToken` errors (`NoSignedInUser`) in `rust/windows/io/src/limiter/sign_in.rs`, deferred RTSS startup off the async runtime until interactive sign-in, preserved shared-lease multi-stream protection, and serialized `display_limiter` warning refreshes (`d342cfd112`).

</details>

## New in 7.9.3

**A major full-stack throughput and low-latency performance upgrade across capture, encoding, packetization, Internet Play, and WebRTC.** Rubylight 7.9.3 switches host video packetization to contiguous pooled packet slabs over single-buffer UDP GSO, overhauls Internet Play and remote WAN/WebRTC pacing for steadier high-bitrate streams and fast congestion recovery, and restores reliable Internet Play on IPv4-only networks.

#### What's new

- **Contiguous packet-slab streaming & single-buffer UDP GSO.** Video packetization and GF(2^16) FEC now write straight into pooled contiguous packet slabs for H.264, HEVC, and AV1 (verified bit-identical to scalar output across all 12 codec/FEC modes, alongside reusable conventional-buffer packetization benchmarked at `47.8 µs` for 192 data shards / 231 packets and `156.6 µs` for 576 data shards / 693 packets in release builds), eliminating per-packet heap allocations on the hot send path (`0.03 ms` host packetize and `0.25–0.30 ms` send jitter on a pre-release 1080p120 HEVC Wi-Fi run).
- **Nonblocking Internet Play & faster WAN/WebRTC recovery.** Internet Play switches to nonblocking polled/batched UDP I/O (`recvmmsg`/`sendmmsg` on Linux and Android) with direct media dispatch, a zero-mutex LAN fast path, WAN-aware tunnel pacing, and IPv6-roam MTU headroom. WebRTC now paces against the active ICE media destination to eliminate burst stalls on remote links, and unified bandwidth recovery climbs back faster after congestion drops (recovering from 4 to 20 Mbps within 10 s under clean feedback in BWE tests).
- **Leaner capture, PyroWave, and AMF hot paths.** Single-lock frame capture handoff, cached cursor policies with coalesced cursor-only wakeups, 4-lane PyroWave detail-FEC hashing (`0.86 ms` mean host time at 1080p60 HDR10 4:4:4 PyroWave), grow-only serialized send buffers, and zero-allocation H.264 long-term-reference rewriting trim CPU and jitter on the default path.

#### Fixes

- **Internet Play over IPv4-only networks.** Fixed a dual-stack rendezvous regression from 7.8.6 where IPv4 datagrams and STUN answers could be dropped on IPv4-only networks such as phone hotspots and carrier-grade NAT. Thanks to **Jason Tsorlinis** (@jtsorlinis, #286).

<details><summary>Under the hood</summary>

- Added contiguous pooled `PacketSlab` serialization for conventional H.264/HEVC/AV1 and GF(2^16) FEC (`rust/core/media-policy/src/packet.rs`, `rust/host/stream/src/video_send/`), feeding single-`WSABUF` UDP GSO batches in `rust/windows/io/src/net/datagram.rs` with zero per-packet `Vec` churn and bounded slab pooling.
- Replaced blocking socket loops in `rubylight-traverse` with nonblocking `poll`/`WSAPoll` readiness waits, Linux/Android `recvmmsg`/`sendmmsg` batching, direct media dispatch, an atomic outer-peer routing cache, drop-on-`WouldBlock` media sends, and IPv6-roam MTU adjustment.
- Fixed dual-stack socket address mapping, scope-preserving `unmap_ipv4`, mapped-bind bootstrap resolution, and wildcard `[::]` STUN judgment in `rubylight-traverse` so IPv4-only peers and hotspots rendezvous cleanly without advertising bogus native IPv6 candidates.
- Synced WebRTC `SendQueue` remote pacing from the active ICE media destination (`!routed_same_link`), added a 1 Mbps floor and widened `u64` arithmetic for automatic remote pacing, and unified `bwe.rs` post-congestion recovery (verified 4→20 Mbps in <=10 s under clean feedback) while keeping congestion and reconnect guards intact.
- Combined capture-handoff locks and cached cursor policy checks in `rust/host/stream/src/stream/capture.rs`, parallelized PyroWave detail-FEC record hashing across four independent 64-bit lanes with sampled-hash reuse, serialized grow-only PyroWave socket send-buffer sizing, and eliminated per-frame heap allocations during AMF H.264 LTR NAL rewriting.

</details>

## New in 7.9.2

This update fixes a startup crash in Vulkan apps and stops repeated audio device changes while Rubylight is idle. It also brings back Guide button emulation for controllers without a dedicated Guide button.

### What's new

- **Separate sound for each display.** Select **Display app (stereo)** as the audio source on each device to hear the frontmost app on its streamed display. Use different apps on each screen. Windows cannot separate two windows that share an audio process.
- **Hold Back for Guide** is back under **Sound & controls → Controllers**. Pick a hold time for all controllers, or override it for one device or app. It stays off by default. The Guide keyboard shortcut is under **Keyboard**.
- **Faster library imports.** Rubylight does less work when scanning large ROM collections and game folders alongside launcher libraries.

### Fixes

- Vulkan games and utilities can start again when the Windows loader asks Rubylight’s HDR layer for startup functions before registering a new instance.
- Audio recovery no longer repeatedly switches Windows defaults when a saved device is unavailable. This could interrupt playback or reset spatial sound.

<details><summary>Under the hood</summary>

- Library scans index installed games and folders so a large collection sharing one emulator no longer needs a comparison between every pair of games.
- The audio watcher separates device arrivals from notifications about its own changes and waits between unsuccessful retries.

</details>

## New in 7.9.1

**The biggest bug-fix and optimization pass in Rubylight's history.** Rubylight 7.9.1 sweeps every layer of the Windows host—capture, GPU conversion, encoding, Frame Warp v2, congestion control, audio, input, virtual drivers, WebRTC browser streaming, Internet Play, and the web console—landing over 220 targeted fixes that eliminate CPU busy-spins, lock stalls, VRAM leaks, recovery blind spots, and security edge cases from end to end.

#### Highlights

- **Zero-spin WebRTC & browser streaming.** Eliminated a permanent 100% CPU busy-spin on the real-time WebRTC input thread during `/play` and `/guest` sessions, fixed a browser `Gamepad` spread bug that killed gamepad input and menus on menu open or alt-tab, restored full relative mouse deltas in `MoveQueue`, and stopped slow or brief guest dips from permanently ratcheting down everyone's shared bitrate.
- **Steadier Frame Warp v2, congestion control & GF(2^16) recovery.** Fixed Frame Warp v2 stillness covariance windup and ghost-lock gain jumps after menus or cutscenes, wired GF(2^16) FEC loss feedback end to end so adaptive bitrate, adaptive FEC, adaptive pacing, and audio redundancy stay active (including high-bitrate PyroWave), and fixed sticky overuse cuts, permanent pacing-ceiling locks, and LTR reference-slot thrashing at high refresh rates.
- **Cleaner capture, encoding & GPU pipelines.** Fixed early-block sender backlog undercounting and AMD AMF pre-analysis lookahead/service-time tracking, moved 30-second HDR ICC disk reads and RTX HDR NVAPI polling off real-time video and input threads, switched pointer/Couch Menu uploads to multi-slot rings, fixed a copy-mode VRAM leak on reshape, and hardened the global HDR Vulkan layer so it never breaks surface probing in other apps.
- **Snappier input, audio & virtual drivers.** Fixed fast key-rollover control-loop spins and modifier leaks on rapid/OSK typing, preserved held buttons across automatic USB/IP controller handoffs, eliminated host crashes in the DSU motion server, made Couch/Party Audio host speaker mirroring event-driven, and hardened virtual display, virtual gamepad, and USB/IP driver lifecycles and self-repair.
- **Hardened security, faster library syncs & rock-solid setup.** Closed a SteamGridDB URL host-bypass SSRF and user-impersonation gaps in Playnite cover conversion, sped up large Steam/Playnite library syncs and Native API auth, protected active streams from Tokio worker starvation and teardown races, and fixed driver repair on LAN-bound hosts.

#### Fixes

**Streaming, capture & encoding**

- **Encoder backlog & AMD AMF pacing.** Fixed early-block video sending undercounting two overlapping frames as one, fixed AMD AMF startup surface limits for pre-analysis lookahead depths 4–7, and prevented a single fast black or loading screen from permanently latching extra encode queue depth.
- **Video-thread stalls eliminated.** Moved 30-second HDR calibration ICC disk reads and 250 ms RTX HDR foreground/NVAPI polling off the real-time video and control threads, switched pointer and Couch Menu GPU uploads to multi-slot rings, cached WGC client-area window crops instead of querying DWM every frame, and replaced the per-frame GPU-busy mutex with an atomic read.
- **Clean sliced-frame aborts & PyroWave stability.** Sliced frames now abort FEC encoding and transmission immediately on stop or abandonment, PyroWave teardown wakes its workers cleanly without lost-wakeup delays, PyroWave VRR moving scenes skip redundant full-frame hashing, and repeat frames no longer cause fresh frames to overshoot the wire budget.
- **GPU & driver hygiene.** Fixed a copy-mode indirect-display VRAM leak on reshape/renewal, flushed D3D11 retained snapshots before returning swap-chain surfaces to DWM, serialized startup PyroWave probing against newly launched streams, prevented concurrent Desktop Duplication startup races, and restricted the global HDR Vulkan layer to hook only extensions actually enabled by each app's instance.

**Frame Warp v2, pacing & loss recovery**

- **Frame Warp v2 stability & responsiveness.** Added excitation-gated forgetting and clean lock clearing so standing still in menus or cutscenes cannot wind up covariance or cause a sudden warp jump on the next camera twitch, precomputed stick integrals and moved heavy fitting off the host lock, and fixed mismatched gain scaling on mid-stream resolution changes.
- **Closed-loop GF(2^16) & LTR recovery.** Wired GF(2^16) FEC status feedback (`0x5502` / `0x5539`) into host adaptive bitrate, adaptive FEC, adaptive pacing, audio redundancy, and keyframe-loss diagnostics (preventing false "decoder stuck" reports under real packet loss), coordinated LTR acknowledgments with client decode submission, and fixed high-refresh LTR slot-0 traps that forced unnecessary full keyframes.
- **Adaptive bitrate & FEC recovery.** Made delay-based overuse detection edge-triggered during queue drain so transient Wi-Fi spikes do not compound bitrate cuts, removed synthetic bottleneck echoes that locked pacing ceilings for the rest of a session, let boosted host FEC step back down on low-packet-rate streams, and accounted for actual negotiated Hi-Res PCM bitrates in stream budgets.

**Browser streaming & web console**

- **Browser `/play` and `/guest` gameplay.** Fixed the permanent 100% CPU busy-spin on the real-time WebRTC input thread, fixed WebIDL `Gamepad` release copying so opening menus, hiding tabs, or blurring the window no longer kills gamepad input, summed relative mouse deltas per frame in `MoveQueue`, added `playoutDelayHint = 0` for guests, and separated WebRTC keyframe gating by drop epoch so stale P-frames never precede a recovery keyframe.
- **Fair guest rooms & low-jitter WebRTC media.** Guest bandwidth estimation now honors `bitrate_adaptation = off` and restores bitrate when a slower guest leaves, RTX NACK retransmissions send unpaced with priority, idle frame pacing anchors to true wall time without a 1 ms shift, and sealed WebRTC pairing preserves its challenge nonce across stray authentication attempts.
- **Web console & Native API.** Fixed overlapping Maintenance panel polling timers, ensured turning Steam ON syncs Steam games immediately, invalidated cached `/stream` video rects whenever banners or toolbars resize above the player, fixed the ROM-profiles settings row layout, cached API token catalogs/patterns (matching HTTP methods case-insensitively) and paired client DER certificates, guarded refused file uploads from starving the transfer pacer, and streamed Native API downloads and hub snapshot ETags without double copies.

**Audio, voice & Stream DVR**

- **Party Audio & host speaker mirroring.** Added generation checks to Party Audio voice slots so rapidly reused slots cannot cross-inject microphone audio, tightened consumer ring-buffer drift bounds, upgraded host speaker mirroring to event-driven WASAPI with proactive low-water silence padding and non-hanging timeout recovery, and fixed Night-mode audio DSP gain spikes when toggled rapidly.
- **Hi-Res PCM, Opus & audio routing.** Fixed Hi-Res PCM post-stall capture buffer bounds, Opus in-band FEC frame-length handling, saved audio-format `cbSize` validation, high-resolution post-stall audio burst pacing, and audio-route lock ordering during watcher notifications and virtual-audio driver installs.
- **Stream DVR.** Continued evicting older instant-replay clips when needed to satisfy the free-disk floor, avoided synchronous encoded-bitstream clones on the video thread while armed, signaled in-band discontinuities whenever raw or sliced P-frames drop before tapping so recordings wait cleanly for the next keyframe, and gave write-check probes unique temp paths.

**Input, controllers, DSU & USB forwarding**

- **Keyboard, mouse, touchpad & Direct-UDP input.** Fixed fast overlapping key-rollover control-loop busy-spins and Shift/Ctrl/Alt modifier leaks on rapid/OSK typing, kept synthetic modifier-wrapped non-HID keys atomic, tracked Direct-UDP neutral-axis fences independently per axis so button presses cannot leave sticks stuck, enforced monotonic Precision Touchpad scan times on burst reports, and hardened local-input takeover across desktop switches.
- **Controllers, DSU & virtual drivers.** Fixed panicking timestamp subtractions that could crash the DSU motion server and host process, stopped 1,000 Hz DSU wakeups when no emulator is subscribed, preserved held inputs across automatic USB/IP DualSense/Steam Deck/Switch 2 handoffs, deduplicated DualSense HID audio reports, kept retiring virtual HID slots locked until deletion finishes, stopped the Steam Controller keepalive loop from spinning on wait errors, and bounded legacy virtual gamepad teardown waits.
- **USB forwarding & USB/IP Repair Doctor.** Host shutdown now waits briefly for active USB/IP detach relays to finish before exiting, USB/IP Repair Doctor runs its installer inside a kill-on-close Job Object and continues past early service-start failures on disabled PnP devnodes, and repair eligibility no longer conflicts with pending reboot states.

**Display management, library, security, Internet Play & setup**

- **Displays & recovery.** Fixed the 1-byte offset bug in VESA E-EDID 1.4 display range-limit parsing, moved the display-recovery journal mutex to the machine-wide `Global\` namespace across Fast User Switching, cleared stale markers when adopting crashed display/HDR state, prevented snapshot restores from colliding with preserved concurrent virtual displays, and narrowed global display locks during creation and teardown.
- **Security, config, backup & migration.** Hardened SteamGridDB cover URLs against backslash host-bypass SSRF, routed Playnite cover conversion through user-impersonated reparse-safe reads, normalized quoted guest permissions, stripped secret keys during `secrets: false` backup restores, tightened support-bundle secret redaction, kept legacy host migrations strictly read-only on source directories, and fixed corrupt paired-state copy recovery, config comment/quote parsing, and exFAT/FAT32 game-settings restores.
- **Library syncs, co-op, Quick Suspend & launchers.** Fixed Playnite named-pipe truncation on large (>2–3 MiB) libraries, capped/cached Steam `appinfo.vdf` parsing and drastically reduced Steam artwork sync syscalls, preserved hand-edited synced games on uninstall/aging, fixed Quick Suspend parent/child ordering under Windows PID reuse, reduced Lossless Scaling and launch-curtain process polling overhead, and stopped Neural Rendering eligibility checks from reading whole game executables into RAM.
- **Internet Play, Wake Relay, setup & Windows service.** Fixed IPv4 unicast Wake-on-LAN and IPv6 link-local wake-relay boot checks, pruned unreachable address families in STUN discovery, ran bucketed and legacy DHT lookups/publishes concurrently, enforced Internet Play punch freshness unconditionally, accounted for outer IPv6 headers and tunnel overhead in tunnel MTU/rate calculations, fixed `setup --repair-drivers --now` on LAN-bound hosts, advanced Windows service `StopPending` checkpoints during long shutdowns, and prevented timed-out crash dumps from deadlocking fatal panics.

<details><summary>Under the hood</summary>

**Capture, encoding, GPU compute & virtual drivers**

- Tracked distinct wire frame numbers for transmitting vs newly opened early-block frames in `video_send/slot.rs` so overlapping frames report backlog `2` instead of `1` against the 2-frame in-flight limit.
- Added an explicit early-stop signal in sliced video `StreamedFrame::push` / `push_blocks` emit closures (`inline_send/sliced.rs`, `video_send/streamed.rs`) so abandoned or stopped sliced frames halt FEC encoding and UDP transmission immediately.
- Moved `hdr_profile::peak_luminance` ICC/ICM disk reads onto an asynchronous background refresh so real-time video and shared ENet control threads always read cached peaks non-blockingly.
- Locked pending/ready mutexes before condition-variable notifications in `pyrowave_send::Sender::drop` and re-checked stop state inside the lock to eliminate 250–500 ms teardown stalls.
- Guarded `capture_worker` cursor-policy and target-list pruning with atomic revision counters, combined `extends_capture` and `pacing_snapshot` under a single `Latest::state` lock, added single-flight startup placeholders per `CaptureKey` to serialize Desktop Duplication creation, and fixed `AdmissionWait::Capture` spurious-wake bounces and consumed-wake delays on pending IDR or dirty Couch Menu overlays.
- Updated inline sliced sending to call `trim_recycled_block`, emit roaming `new_route` warnings, and record abandoned packet counts; reused route/pacing state across inline handoff and send without cloning the packetizer; used effective tunnel-capped packet sizes in tunnelled PyroWave demand/pacing math; and switched armed DVR video tapping to reference-counted bitstream buffers with in-band discontinuity signaling whenever raw or partial sliced/joined P-frames drop before reaching the tap.
- Fixed AMD AMF `startup_limit` in `encoder_backlog.rs` (`(depth + 1).max(4).min(AMF_SURFACE_LIMIT)`) for pre-analysis lookahead 4–7 and replaced the non-decaying all-time minimum `service_time` latch with rolling/decaying tracking.
- Dispatched only `needed = (count - 1).min(workers)` workers in `packet/parallel.rs` (`Pool::for_each_with`) instead of waking idle threads when `count == 2`; added coarse/early-exit sampling to PyroWave `DetailFec::observe` on VRR/fractional frames (keeping `sample_mask` adapting cleanly after small late frames); accounted for intervening repeat frames in PyroWave `Interval::next`; and passed `fec_gf16` into `WireBudget::minimum_encoder_kbps`.
- Flushed D3D11 retained-snapshot `CopyResource` work before returning IddCx swap-chain surfaces in `rubylight-vdisplay`, batched D3D12 ring + retained-snapshot copies into a single `ExecuteCommandLists` submission, validated `u64::MAX` (`INVALID_HANDLE_VALUE`) in `SetHardwareCursorRequest`, rejected `clock_10khz == 0` in virtual EDID detailed timing descriptors, and propagated `disarm_ddi` results in `clear_hardware_cursor_local`.
- Converted `compute/convert.rs` pointer uploads and `compute_menu.rs` Couch Menu uploads to multi-slot upload rings; poisoned `slot.fence = u64::MAX` before `compute.execute` in `FrameWarpGpu::submit` and preserved stuck fences in `compute_hdr_stats::executed`; evicted `Handoff::imported` textures in `idd_push` copy-mode `reshape`/`Renew`; incremented `cache_epoch` and dropped `Compute::opened` before releasing evicted COM refs in `Handoff::drop`; attached `present_timing::Stamper` to the input desktop and cleared stale foreground PIDs on null HWND; cached WGC client-area window crops to eliminate per-frame DWM ALPC calls; validated non-null/non-negative `AVPacket` pointers/sizes in `ffmpeg::Codec::drain`; and released `AMFSurface*` on `validate_surface` failure in AMD Direct Capture.
- Validated instance handles and per-instance enabled extension hooks in `rust/vulkan-layer` (`vkGetInstanceProcAddr` / `vkGetPhysicalDeviceProcAddr`) before returning hook pointers.
- Checked active sessions after publishing standard codecs and acquired `optional_probe` before startup PyroWave probing; switched RTX HDR 250 ms tuning off blocking `current_app.lock()` and off the video thread; and moved `LAST_GPU_BUSY` telemetry to a lock-free atomic.

**Frame Warp v2, congestion control, FEC & cross-boundary transport**

- Added excitation-gated directional forgetting to Frame Warp v2 RLS (`rls.rs`, `rls_joint.rs`) and cleared `locked`/`warm_locked` whenever `best` clears; precomputed `StickIntegrals` and moved heavy v2/lens fitting off `FrameWarpHost` lock without running redundant legacy `Lens` alongside `LensFast`; cached previous thumbnail histograms/block means using fixed stack arrays in `scene_change`/`motion::measure`; rescaled `V2State` thumbnail gains by `new_thumb / old_thumb` on dynamic resolution changes; and updated stored picture dimensions when saving locked v2 priors.
- Wired GF(2^16) FEC status feedback (`0x5502` / `0x5539`) end to end so host audio redundancy, `HostAdaptiveFec`, `LinkRate` (including PyroWave + GF(2^16)), adaptive burst pacing, and keyframe-loss storm diagnosis all stay active under loss; coordinated host LTR confirmation with client post-gate/post-submit `0x0350` acknowledgments; fixed LTR candidate cost evaluation, high-refresh slot protection, and `self.pending` cleanup on `invalidate()` fallback.
- Reset `Trendline::usage` to `Normal` on non-firing overuse updates during queue drain; stopped pushing synthetic bottleneck pacing echoes on clean groups and cleared bottleneck state on stale-feedback reset; preserved clean-packet accumulation across `HostAdaptiveFec::tick` windows; fixed `ClientFec::observe` report bucketing and log-space `tail()` underflow; switched `Performance` timestamp deltas to `saturating_duration_since`; used `negotiated_audio_kbps` in `stream_policy::share_breakdown`; clamped zero divisors in `network_pacing.rs`; used `saturating_add` in `LinkRate::on_status`; added bounded decay to `LinkRate::encoder_floor`; fixed `SentLog::drain` seq-lock ordering for non-TSO architectures; and set `Negotiated::webrtc` `launch_fec = 0`.
- Coordinated `performance` and `stutter` snapshots in `Stats::stutter_window`; dropped `automatic_pacing` mutex before logging/warning; stored `audio_redundancy_active` under lock, refreshed `fec_split` when adaptive FEC decays to baseline, and snapshotted `ClientFec` params outside the 1,020-shard search; pre-constructed `LessSafeKey` per session in `RoamTable`; and included `TUNNEL_OVERHEAD` and outer punched IPv6 address-family checks in `inline_send` and `video_send/mtu.rs`.

**Audio, voice & Stream DVR**

- Guarded `Night::resume` against near-zero `total_db` cancellation and clamped rescaled `leveller_db`/`compressor_db`; tightened `PartyVoiceSlot` consumer drift bounds with post-read write-position checks; added monotonic `AtomicU64` generations to `PartyVoiceSlot` / `PartyTap` to prevent ABA slot cross-injection.
- Switched `CouchMirror` to event-driven WASAPI (`AUDCLNT_STREAMFLAGS_EVENTCALLBACK`), proactive low-water silence padding, proper `IAudioClient`-before-event drop ordering on setup errors, and generation-gated detached thread journal/recovery cleanup so timed-out workers cannot clobber newer active mirrors; dropped `audio_route::ACTIVE` before restore-watcher notifications and multi-second driver installs, preserved pending `capture_before` recovery journals across `apply_virtual_format` while stripping `capture_before` under `JOURNAL_FILE` whenever `MicrophoneRoute` owns recording, and serialized format-failure rollback under `ACTIVE` and recovery reads under `JOURNAL_FILE`; used actual output sample rates in `CaptureSamples::read_into` jitter bounds and `AudioClock` cadence diagnostics; used `self.frames` for Opus in-band FEC decode; validated `WAVEFORMATEX::cbSize` before COM `SetDeviceFormat`; paced post-stall audio drains via the waitable `Timer`; exited `mic::keep_gain` when gain is absent and cached legacy CBC mic keys per launch; and kept `audio_app_route` sweep deadlines, cached watched exes, and unlocked error-path process scans.
- Continued evicting `ClipKind::Replay` entries in DVR quota planning until the free-disk floor is satisfied; used unique `.write-check-{pid}-{seq}` paths and age-gated sweeps in `dvr_store`.

**Input, controllers, virtual drivers, DSU & USB forwarding**

- Replaced panicking `Instant::duration_since` with `saturating_duration_since` in DSU `Clients::subscribers`/`prune`; gated `dsu::observe` wakeups on an `AtomicBool` subscriber flag outside the state lock; and swept all cleared session slots in DSU `Slots::apply`.
- Tracked per-axis expiry arrays (`[[Option<Instant>; 4]; 16]`) in `StreamFences::note` so button presses no longer clear active neutral thumbstick/trigger fences early.
- Ordered `deferred_key_releases` by due time and flushed pending batches plus wrapped deferred modifiers before injecting new keypresses; kept `with_modifiers` atomic via `SendInput` for non-HID targets; coalesced virtual HID mouse ops with unapplied-suffix fallback; added a sleep/resume reopen grace window for virtual HID Precision Touchpad; cleared `plugged` on mid-stream USB/IP mouse disconnects; and enforced signed-modular monotonic scan times in `PrecisionTouchpad::scan_time`.
- Preserved held gamepad states across virtual HID to USB/IP DualSense/Steam Deck/Switch 2 handoffs; deduplicated `DualSense::hid_output` audio-pending flags; eliminated per-ms heap allocations and `powf` calls in DualSense USB/IP iso handling; checked served endpoints in USB/IP `report()` `more_ready`; filtered ASCII bytes in `SteamDeck::new` serials; kept `rubylight-vgamepad` virtual HID slots in `Stopping` until device deletion finishes and exited `sc26_loop` cleanly on `WAIT_FAILED`; released `SLOTS`/`STRANDED` locks before stranded unplugs, kept `profiles`/`active` consistent on unplug error, and cleared `guide_override` on last disconnect; bounded legacy virtual gamepad notification teardown waits with a reaper thread; fixed `usbip_pad` stdout/stderr pipe draining; rate-limited unmapped paddle warnings and moved `GamepadThread` init outside `SEND_ORDER`; fixed `Hotkey::register` timeout cleanup; throttled UIA `ValuePattern` text-focus fallbacks; fixed `local_input` desktop-switch retries, pre-throttle `GetRawInputData`, error-cache poisoning, and `RIDEV_DEVNOTIFY` eviction; moved cursor blank-check and shrink/encode outside `ClientCursor` lock; and recognized controller-0 release in co-op pad routing while controller 1 is active.
- Awaited active USB/IP detach relays during host shutdown (`h.usb.wait_drained`); wrapped `usbip_doctor` bundled installer runs in a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object with bounded pipe draining; continued past non-fatal `StartServiceW("usbip2_ude")` failures on disabled PnP devnodes; set `can_repair = false` when `RestartRequired`; and used checked multiplication in shared `usbip::iso_descriptors`.

**WebRTC, Web Console & Native API**

- Armed WebRTC `Core::wait` stale deadlines only for channels holding active state using `max(channel + STALE_AFTER, latest + OVERALL_STALE_AFTER)` and filtered owner pad watchdog checks strictly to owner pads; replaced `{ ...pad }` spread on browser WebIDL `Gamepad` objects with explicit property copying (`releasedPad()`) and scheduled `requestAnimationFrame` before polling with error isolation.
- Respected `bitrate_adaptation` in guest BWE and recomputed `owner_target.min(min_guest_bwe)` on updates and disconnects; added monotonic drop-epoch keyframe gating in WebRTC media queues; summed relative `'mouse-move'` deltas in `MoveQueue` with backpressure ordering; anchored idle `SendQueue::fill_batch` against true `now`; sent `VIDEO_RTX_PT` unpaced with priority; deferred `GuestInbox` JSON parsing until queue eviction is needed; snapshotted `challenge.nonce` into `PendingPairing` and rejected `authenticate` while pairing is pending; added `playoutDelayHint = 0` to `GuestStream`; ran `routed_link` via `spawn_blocking` and fixed PC-owned guest room stream counts; sliced AV1 frames with leading temporal delimiters without double copies; and deserialized WebRTC input/gamepad JSON directly into typed enums with `match`-based key lookup.
- Normalized quoted guest config keys (`guest_join`, `guest_default_permission`), checked 45 s approval expiry and device deduplication in `multiclient::Guests`, and gave answered requests their own cleanup grace window.
- Cached `token_catalog()` and pre-parsed token hashes/scope regexes in memory (matching HTTP methods case-insensitively against the offered catalog and deduplicating `scope.path` on issue); cached parsed client DER/fingerprints in `PairedState::client_by_certificate`; skipped/bounded refused file-upload drains; streamed Native API downloads directly with disconnect-aware pacing; stream-hashed `/api/native/v1/hub/snapshot` ETags in one pass; checked console TLS certificate validity windows on load; and used constant-time comparison for 256-bit power confirmation tokens.
- Guarded Maintenance panel `setTimeout` loops against overlapping refreshes; fixed `LauncherSources.svelte` Steam toggle immediate sync; cached DOM rects (invalidating cached `<video>` rects in `Stream.svelte` when banners or toolbars shift vertical layout) and removed per-frame `JSON.stringify` pad comparisons in browser clients; and fixed `SettingRow.svelte` `'rom-profiles'` grouping and `hasCoverApiKey` propagation.

**Display management, session lifecycle, library, security, Internet Play, setup & tooling**

- Fixed 1-byte shifted offsets in VESA E-EDID 1.4 `0xFD` Display Range Limits parsing; moved the display-recovery journal mutex to `Global\`; cleared `stale` and stamped current host PID on adopted display/HDR recovery entries; kept prior `VirtualDisplay` registration in `OWNED` on `maintain()` rollback; prevented `Snapshot::restore_excluding` from colliding at `(0, 0)` with preserved concurrent/remote displays or leaving zero active displays at `(0, 0)` (with case-insensitive display ID matching); returned early in `remote_display::disconnect` when nothing was removed; narrowed `DISPLAYS`/`SETTINGS`/`OWNED` mutex scopes while keeping expiring display guards registered in `SETTINGS` across Win32 `restore_settings` and `display_recovery::release` until `display_lock` releases; fell back to calling-thread execution if `on_input_desktop` thread spawn fails; slept until `retry_at` in `Retained::create_options`; gated `DisplayRecoveryRetry` checks on backoff; combined Radeon profile `gpu`/`panel` queries into one worker call; checked `RUNDOWN_MAX` before `DuplicateHandle` and validated `PosterBitmap` buffer sizes; and collected all active sessions' outputs (ignoring `Off` session images) in multi-session `CurtainState`.
- Respected `launch_owns` in `Machine::stopping()`; coordinated wedged-teardown reaping with `launch_transition`; offloaded blocking NVHTTP/pairing/probe/updater/maintenance/neural work onto `spawn_blocking`; made `--creds` edit only credential/revocation state without running `Host::load`; batched disconnect `paired.json` updates into one write; ran full teardown hooks in `replace_launch_app`; centralized host-busy guards across power, updater, golden display, and backup restore; canceled stalled launches from tray Stop/Quit; added RAII reset to `AutoLockWatch`; computed Quick Suspend freeze depth from true process-tree roots using a single snapshot and unlocked bounded helper waits; validated process start times in Steam and background-window trackers; shared one process/window snapshot across launch-focus/curtain/watch ticks; throttled `adopted_running()` outside `current_app` lock; improved Lossless Scaling negative PID caching, persistent-launcher retargeting, active-owner-tracked bounded/serialized startup journal recovery (skipping live sessions), `apply_game` rollback, and cleanup; unlocked RTSS `limiter::STATE` around external IPC and replaced 2 ms pipe polling; parsed PE import tables instead of reading whole `.exe` files in Neural eligibility checks, serialized cold Neural probes, and avoided double-walking identical folders while always walking game folders with full anti-cheat scan depth across junctions; normalized `..`/duplicate separators and required drive roots in co-op path checks, honored `OWN_STATUS_TTL`, and cached COM automation / hoisted ACL setup out of co-op retry loops.
- Validated SteamGridDB cover URLs strictly against backslash host-bypass SSRF; routed Playnite cover conversion through user-impersonated reparse-safe reads; fixed Playnite named-pipe `MAX_PENDING_BYTES` double-counting and switched to overlapped event waits; unlocked `LaunchState` during Playnite process scans; capped, cached (preserving already-cached hits across 256-entry evictions and concurrent stamp rotations), and bounds-checked Steam `appinfo.vdf` parsing; precomputed validated Steam artwork directories and merged portrait/hero passes; checked `.meta` before reading Steam covers (tracking `portrait=ok`/`portrait=pending` so fallback covers past the per-pass Store budget still upgrade to 600×900 portraits on later syncs), serialized syncs, and added error backoff; removed duplicate Steam scans and unlocked cold discovery caches; ran `hand_over()` before pruning uninstalled/aged apps in third-party launcher and Playnite sync; eliminated quadratic sync/reorder loops and full DOM `catcache.bin` parses; fell back from `hard_link` to `rename` on exFAT/FAT32 in game-settings restores; fixed legacy pacing override migration, read-only migration imports, config comment/escaped-quote parsing, `null` per-device app overrides and uppercase `'X'` resolution parsing, corrupt `paired` copy-fallback reset, `secrets: false` backup stripping and disk-staged rollback, `log_redact` secret patterns and 5-part OIDs, linear `session_history` pruning, streaming opaque clipboard PNG encoding, clipboard UTF-16 limit/ANSI `DROPFILES`/single-open image probing, clipboard file-paste sequence tracking and disconnect cancellation, DER-based invite pairing matching, and cached webhook secrets.
- Fixed IPv4 unicast Wake-on-LAN and IPv6 link-local `scope_id` wake-relay boot probes; pruned unreachable address families in STUN discovery; ran bucketed and legacy DHT lookups/publishes concurrently; enforced punch timestamp freshness unconditionally on Internet Play host slots; replaced the 128-word tunnel anti-replay shift with an O(1) ring buffer; added persistent-error backoff in tunnel loopback forwarding; fixed plain audio RTP sequence numbering and control AEAD AAD alignment; removed redundant second boot UPnP discovery rounds, reused a shared UPnP HTTP client, avoided repeated wake-relay ACL rewrites and double interface scans in invite creation, throttled updater download locking, and initialized startup logging early.
- Fixed `setup --repair-drivers --now` idle checks on LAN-bound hosts; snapshotted held TCP/UDP ports once in side-by-side port selection; fixed `TOKEN_USER` alignment and `oem*.inf`/registry-loop hygiene in setup; guarded null `lpSockaddr` and switched interface/WoL scans to `GetIfEntry2Ex(MibIfEntryNormalWithoutStatistics)`; hardened Windows Firewall diagnostics (`VARIANT` type, active enabled profiles, TCP/UDP protocol); advanced Windows service `StopPending` checkpoints during shutdown; avoided deadlocking fatal panics after timed-out crash dumps; preserved PowerShell stderr in wake helpers; and fixed `look_probe` deadline tracking and `gpu_load` empty-sample guards.
- **Diagnostics, tooling & test hygiene:** Added comprehensive host-to-Nightjar protocol contract tests (GF(2^16) feedback, LTR ack + re-anchor gating, Direct-UDP fences, capture-clock sync, Hi-Res PCM, and 7.x control extensions) and replaced flaky wall-clock test sleeps; forwarded `BUTTERPOLLO_TIMING_RECORD`/`RUST_LOG` into elevated E2E runs; fixed sibling-directory escaping and UTF-8 slicing in WebRTC test helpers; guarded all mutating `tools/release_prep.py` steps against prior errors; terminated hung SSH stepper processes before closing stdout in `linkspeed.py`; and fixed hardware-check runner flags, artifact-name collisions, relative path resolution in `focus_ab.py`, and handle/process cleanup across release and hardware A/B harnesses.

</details>

## New in 7.9.0

**Hibernate your PC from paired devices, exact fractional refresh rates, and steadier frame capture.** Rubylight 7.9.0 adds Hibernate PC support, applies exact 59.94 / 119.88 / 23.976 Hz display modes, and cleans up occasional repeated capture frames and USB forwarding edge cases.

#### What's new

- **Hibernate PC from paired devices ([#268](https://github.com/RamazanKara/Rubylight/issues/268)).** Devices granted **Sleep and hibernate PC** can now hibernate an idle PC whenever Windows has full hibernation enabled, including Modern Standby laptops where Sleep PC is unavailable.

#### Fixes

- **Fractional refresh rates.** Virtual and physical displays now apply exact 59.94, 119.88 and 23.976 Hz modes when requested instead of rounding to 60, 120 or 240 Hz, keep fractional frame limits across reconnects, and restore physical displays accurately back to 60.00 Hz when a stream ends.
- **Frame pacing.** Fixed occasional repeated frames when Windows Graphics Capture delivers two updates of the same game frame.
- **USB forwarding ([#264](https://github.com/RamazanKara/Rubylight/issues/264)).** Fixed USB/IP configuration queries for dongles that stall standard reads and prevented stale replies from a closed connection from affecting a new client.

<details><summary>Under the hood</summary>

- Added the additive v1 native API endpoint `POST /api/native/v1/power/hibernate`, capability `power.hibernate` (gated on `HIBERFILE_TYPE_FULL`), and webhook event `power.hibernate`. Power confirmation tokens are scoped to the actions each device is allowed to run.
- Tightened refresh-rate matching to a 5 mHz tolerance for explicit fractional requests and symmetric restoration, added exclusive virtual-display lease retiming for integer-to-fractional RTSP refinements, and routed live FPS virtual-display retiming through the display lease with a per-display generation counter.
- Updated `butterpollo-media-policy` capture admission to wait out non-updated duplicate Windows Graphics Capture callbacks before claiming the next slot, while still flushing final frames if the source goes idle.
- Tagged USB/IP links and writers with a monotonic client generation in `butterpollo-input-policy` and answered host `GET_CONFIGURATION` requests from tracked device state.

</details>

## New in 7.8.10

**Smoother camera pans at 60 fps on a 120 Hz screen.** Rubylight 7.8.10 fixes a timing glitch that could make motion hitch even while the frame counter held steady.

#### Fixes

- **Frame pacing.** When a game runs at 120 fps and you stream at 60 fps, Rubylight could repeatedly skip a source frame while trying to line up with a fixed 120 Hz display. The fix applies automatically with clients that report display timing.

<details><summary>Under the hood</summary>

The host now checks whether moving capture by one source frame actually gave the client more time before the next refresh. If the display deadline moved by the same amount, Rubylight stops repeating that adjustment and keeps tracking clock drift.

</details>

## New in 7.8.9

Rubylight 7.8.9 fixes a repeated Radeon driver warning and restores your Windows scaling choice when you reconnect.

#### Fixes

- **Radeon.** Starting an AV1 stream no longer triggers the false driver update prompt reported on the RX 9070 XT (#283).
- **Virtual displays.** Choosing **Keep** leaves your Windows scale alone again. Since 7.8.6, reconnecting could reset a 1440p display to 175%. Choose **Recommended** for automatic scaling by resolution. A scale requested by Nightjar still takes priority. Thanks to **Jason Tsorlinis** (@jtsorlinis, #282).

<details><summary>Under the hood</summary>

Rubylight now sets the AMD encoder’s lookahead depth only when the driver reports that pre-analysis is active.

</details>

## New in 7.8.8

Rubylight 7.8.8 improves stream recovery when an encoder falls behind and makes it easier to check the picture format negotiated with your device.

#### What's new

- **Live colour format.** Home and copied diagnostics show the stream’s bit depth and whether it uses 4:2:0, native 4:4:4 or packed 4:4:4. Thanks to **Ben Clarke** (@bclarke123, #272).
- **Stream details on phones.** The format now has a full line below the cover. Opening the details takes you to the device shown on Home, even as another device disconnects.

#### Fixes

- A stream can recover when the encoder stops returning frames on a still desktop.
- An AMD encoder with a full queue can drop a late frame while keeping the frames needed for recovery.
- The on-screen keyboard can open again after you disconnect while a text field is gaining or losing focus.
- A still picture no longer makes the time from presentation to transmission look longer than it was. The timing breakdown also includes encoding time from older hosts.
- If the NVIDIA output worker stops after a driver error, Rubylight now reports the original error more reliably.

<details><summary>Under the hood</summary>

- The NVIDIA encoder avoids redundant texture checks and reuses conversion settings. Its output worker skips unnecessary locks when there is no bitstream to collect.
- When Rubylight confirms a direct Ethernet connection at both ends, regular video frames can start with 10% error correction. Recovery frames and explicit settings keep their usual protection.
- Delay-based congestion control waits for valid timing feedback before tracking individual packets.

</details>

## New in 7.8.7

Rubylight 7.8.7 limits display changes after a Windows device failure and picks up controls held while a virtual USB DualSense connects. Help & diagnostics now tells you where to look when a stream says 60 fps but motion still stutters.

#### What's new

- **A closer look at stutter ([#267](https://github.com/RamazanKara/Rubylight/issues/267)).** The log analysis in **Help & diagnostics** now tells you when the game or desktop produced too few new pictures and when capture from a virtual display fell behind. Repeated pictures can keep the stream counter at 60 fps while the game looks choppy. The report suggests what to check during play, including the game's frame cap and the display refresh rate.
- **A separate diagnosis for network delay.** When video backs up and Rubylight lowers the bitrate, the report now explains why you can feel input lag even if every packet gets through. It suggests pausing other transfers and comparing the same scene.

#### Fixes

- **A monitor that keeps coming back on during an exclusive stream ([#263](https://github.com/RamazanKara/Rubylight/issues/263)).** If Windows reports a device failure while saving the exclusive display layout, Rubylight stops repeating the save. It limits attempts to switch a returning monitor back off and warns you on the stream card if it stays on. Your display choice and desktop recovery information are preserved.
- **Held controls work as soon as the USB DualSense connects ([Nightjar #346](https://github.com/RamazanKara/nightjar/issues/346)).** With the USB DualSense profile selected, you no longer have to let go and press again if you were holding a button, trigger or stick while Windows was connecting the virtual controller. A button you already released stays released.
- **Packet loss advice covers Ethernet too.** A growing queue could be mistaken for packet loss. When the log does show missing packets, the suggested checks now include link speed and cabling at both ends of a wired connection, alongside the Wi-Fi checks.

<details>
<summary>Under the hood</summary>

- **Exclusive display recovery.** Saving a layout can apply the display mode again. After Windows error 31 (`ERROR_GEN_FAILURE`), Rubylight leaves a monitor on the third time it comes back within five minutes, even if Windows refused an earlier attempt to switch it off. Each monitor has its own count. Rubylight waits through the secure desktop and keeps any earlier saved layout available for restoration.
- **Controller startup.** The virtual USB DualSense starts with the latest state received from the client, including Back-to-Home and Guide. Disconnecting, parking the controller or failing to attach it clears the pending state.

</details>

If you play with Nightjar, [Nightjar 7.8.4](https://github.com/RamazanKara/nightjar/releases/tag/v7.8.4) also fixes choppy windowed playback on high-refresh Windows displays and speeds up browsing large game libraries.

**Tested.** The full local checks, `rust\build.ps1` and Windows CI passed. The signed build passed the upgrade, display and protocol checks and [all 11 streams](https://github.com/RamazanKara/Rubylight/releases/download/v7.8.7/VALIDATION.json), including HEVC at 120 and 144 fps and PyroWave HDR 4:4:4. The receiver decoded 10,192 frames with zero decode errors. The [Moonlight client check](https://github.com/RamazanKara/Rubylight/releases/download/v7.8.7/REAL-CLIENT.json) received 120.15 fps with AV1 and 120.27 fps with HEVC in HDR. The exclusive display tests at 2408 × 1506 ran at 60 and 120 fps. The retry loop in #263 is fixed. The original RTX 5090 device loss still needs confirmation.

## New in 7.8.6

Rubylight 7.8.6 is a hardening and polish release from a full codebase audit: streams recover instead of wedging, encoder and tunnel pacing stop wasting frames, setup says plainly what it did, and the console, tray and couch menu ask before destructive actions. Internet play now works over IPv6-only networks, browser guests get trickled ICE, a shared bandwidth budget and honest codec errors, and a creator's pairing secret no longer crosses the LAN in clear text.

#### What's new

- **The couch menu can change picture settings.** Its Radeon page lists the driver's toggles, choices and sliders by name and writes them through the same journaled path as the console (permission rechecked at the press, Restore behind a confirm); the preset row saves the device's preset for the next stream. Focus moves and confirms tick once in your hands, a new **Couch menu text size** setting sizes the panel, menu changes apply without reconnecting, and turning every open-way off closes an open menu at once instead of leaving it frozen.
- **Internet play works on IPv6-only networks.** The rendezvous socket is dual-stack where the host listens on IPv6, the host publishes its own global IPv6 addresses alongside STUN endpoints, and STUN is asked over IPv6 where it has addresses — so an IPv6-only friend can punch back to the PC, and wake relays can enroll over IPv6 and wake by unicast as well as broadcast. Hosts without IPv6 keep the IPv4 path exactly as before.
- **Browser guests get a fairer, clearer stream.** Pages trickle ICE candidates as the browser finds them, guests share one bandwidth budget driven by the smallest guest estimate (a guest the uplink plainly cannot carry is refused with a reason), codec mismatches name the codec and profile with a plain ask to switch the host to H.264, failed ICE restarts rejoin instead of freezing, dropped guests rejoin with backoff, and stalled browser input lets go of held keys instead of leaving them pressed on the desktop.
- **Frames reach the client sooner, with less encoder churn.** Finished encoder output is collected as soon as the encoder signals completion (up to a frame period sooner), bitrate increases are coalesced to 5% steps or four a second while recovering (removing drain/reset/forced-keyframe storms on NVENC), a refused NVENC bitrate is tried once and kept at the old rate with a correctly named warning, and idle Desktop Duplication backs off to a 10 ms wait instead of polling every 500 µs.
- **Destructive actions ask first, and problems stay visible.** Quitting a stream, discarding edits, resetting a display arrangement, revoking a watched guest link, creating a full-control token, and every tray stop/quit/restart now confirm (tray defaults to No). Error toasts for failed saves, token revokes, game removals, launcher saves and pairing stay until dismissed, invalid drafts name their problems with a Review action, and a page that fails to load after an update offers Reload instead of spinning.
- **WebRTC pairing from another device is sealed, and plain pairing is refused.** Updated clients send an ephemeral P-256 key and the host seals the new device secret to that one attempt, so it never crosses the unencrypted LAN WebSocket. **Deliberate break:** older TV apps that pair over plain `ws://` have no key to seal to and are now refused before any PIN is asked, with a message naming the requirement — use the updated `/play` page or pair over HTTPS. This feature is off by default; pairing from this PC over loopback is unchanged.

#### Fixes

**Streaming, capture and encoding**

- **A stream that cannot finish closing no longer blocks new ones forever.** A teardown wedged past a minute is forgotten and its game stopped, instead of every later launch answering "still closing" until the host restarted.
- **WebRTC HDR survives a brief HDR blink** (the same two-second grace GameStream had), and HDR returns need a steady second before the stream switches back, so flickering display modes no longer rebuild the encoder back and forth.
- **High-refresh checks read the right EDID numbers**, including the +255 Hz flag, **displays that never come back expire out of recovery** instead of blocking it forever, **virtual display scaling is journalled** (and reset to Windows' recommendation when unconfigured), **cloned displays can be arranged**, and the display map shows fractional rates like 59.94 Hz.
- **AMD Direct Capture notices a lost GPU even while its frame pool is full**, encoder rebuilds that keep being refused now back off and give up inside the recovery window instead of recreating every frame, finished GPU work is released during the session instead of accumulating to teardown, a virtual-display driver loss follows the device-loss recovery path, capture creation retries briefly through a driver reset, and the texture caches are bounded so long sessions do not pin every texture ever opened.
- **Audio device changes are tracked even if route upkeep fails to start**, Mouse Keys left on by a crashed host are restored at the next start, a second held key no longer steals the first key's repeat, dropped capture backlogs no longer click, and audio left behind by a stall is sent at packet pace instead of in one burst. Stream DVR warns when clips would be silent on PCM/Dolby passthrough streams.
- **Keyboard input survives an in-place update (#269).** If the virtual keyboard's first write after a driver reinstall goes to a child device that is not started yet, the driver now retires that child instead of swallowing every key until the host restarts — the host falls back to injected keys for that stream and the next stream recreates the keyboard. Setup also restarts the gamepad driver device and waits for it to settle when its package changed, so the new host never opens against a half-restarted stack.
- **Clips are honest about space and success:** in-progress recordings count toward the quota before a save, room-making re-checks freed bytes instead of trusting the plan, cut-short recordings report Failed (salvaged part kept) rather than Saved, settings changes apply to the running stream (the folder still changes next stream, and status says so), recovered clips keep their game and time, orphan files are swept when the replay buffer arms, the quota display counts what is being written, and long clip writes no longer stall intake or leak into the next stream.

**Console, tray and library**

- **Quieter notices, correctly aimed.** The console no longer toasts successes its pages already show, repeated warnings collapse into one, a settings save shows one notice, wake/restart problems that need action stay until dismissed, saving a synced game once explains that future syncs will no longer rename or remove it, and a settings restore names the snapshot of your previous settings. The tray confirms stop/quit/restart (No preselected), works from the keyboard, badges by shape instead of colour alone, shows monitor/input sessions, and no longer balloons pairings, starts or backup successes.
- **Launcher and Steam syncs respect your edits.** Moved or renamed launcher games follow their new target/name, hand edits (changed command, picked cover) hand the app over to you instead of being overwritten or deleted by the next sync, a downloading game no longer retriggers a full Steam sync every 30 seconds, cover downloads are budgeted per pass, stale covers are swept, replaced launcher art is picked up, SteamGridDB only asks about recognisable games and no longer sends your version, Epic duplicates and Xbox multi-program packages resolve correctly, and the Add games list reuses a recent scan.
- **Game-file restores never run inline under the session lock**, app-library reloads stamp before reading (a mid-read write is picked up next time, an unreadable file retries only once it changes), and a damaged paired-devices file is moved aside as a `.bad` backup with a loud warning instead of stopping the host — restore the backup to get pairings back; sign-in credentials stay strict.

**Network, pairing and security**

- **Tunnelled video fits the path** (1400-byte budget incl. encryption, tunnel sealing and outer headers, overhead counted by the pacer, on every send path), **gigabit clients without a link hint are paced again** (line-rate bypass now needs 95% of link speed), FEC workers run above normal priority, the shared socket buffer only grows, and ping-socket/probe/control-restart failure handling no longer spams logs.
- **Legacy Moonlight pairing can only start from the local network** (its 4-digit PIN was recoverable offline from a captured handshake), **API tokens can no longer enroll devices** (PIN/OTP/QR need a signed-in session; token permissions the host will refuse are marked host-sign-in-only and unselectable, and quitting a game or installing an update counts as full control), **console sign-in fails closed without its CSRF cookie**, and **wrong usernames cost the same derivation work as wrong passwords**.
- **A device that cannot stream hears why** — not-paired, disabled and not-permitted answers now name their own fix. Couch Party Audio requires the launch opt-in it was offered, and link-notice subscriptions are accepted only when the host offered them.
- **Hosts are findable on real LANs:** mDNS advertises Ethernet/Wi-Fi addresses instead of overlay ones (overlay-only PCs still advertise), an IPv6-only listen option exists, PPPoE default routes count as uplinks again, invites no longer publish Teredo/6to4/documentation/tunnel addresses, browser guests are not offered VPN tunnel addresses, and a host reachable only via WAN is tried again through a VPN after repeated local failures instead of being held back forever. When discovery finds nothing (multicast-blocked networks), clients now probe their own subnet once, boundedly, and the PC list says so.

**Setup and service**

- **Setup tells the truth about drivers and leftovers:** on Windows before 23H2 it says the virtual display driver needs the newer Windows (and records why for the console) instead of silently skipping it or claiming a repair worked; the confirmation dialog no longer promises it installs there. Uninstall now keeps Rubylight's own drivers unless `--remove-drivers` is passed and reports restart-required (3010); factory reset deletes the whole data folder including clips, backups and `.untrusted-*` copies, and says so.
- **Setup is safer to run twice:** one setup at a time (second instance gets a clear message), a power cut mid-import is recognised and re-imported instead of stranding settings, a LAN-address host is treated as possibly streaming, downgrades are refused against the running host as well as its Apps entry, `--repair` only trusts Rubylight's own service (and reinstalls it when only files remain), and non-Rubylight hosts are named before setup stops them.
- **Post-install cosmetics no longer fail a finished install**, except securing the settings folder, which retries after service start and then warns prominently on its own. A PC that cannot run Rubylight is refused before the administrator prompt, declining it exits quietly, and stale setup tasks, staging and shortcuts are swept on start/uninstall. Other users' per-user installs are now noted in the summary.
- **The service notices a wedged host** (session-heartbeat watch during sessions) and **stops restarting a host that keeps failing to start** after five failures in five minutes, leaving a marker the next host start surfaces once in the console warnings; shutdown waits and helper-task output are bounded, and startup threads that never report in fail with a named ten-second timeout instead of hanging their caller.

**Settings**

- **Error correction has one limit everywhere:** the FEC setting stops at 80% in the console, saves, bitrate budget and on the wire (PyroWave's critical-layer share keeps its own 0–255%); invalid values are refused at save time instead of failing every stream; saved times are clamped to what is enforced; removed settings warn once by name instead of vanishing silently; shadow/file-only settings (WGC copy modes, frame pacing prediction, send thread) are documented in the guide; and the preset descriptions now describe the treatment actually applied instead of presenting removed per-encoder keys.
- **The language setting is labelled for what it controls:** "Couch-menu and fallback console language" (the main web console stays English), and Couch Menu strings are now translated for Bulgarian, Czech, Hungarian, Japanese, Korean, Polish, Russian, Turkish, Ukrainian, Vietnamese and Chinese.

<details>
<summary>Under the hood</summary>

- **Protocol discipline:** messages are read only at the version the receiver parses; newer feature versions surface as "update the host" instead of silently dropping frames; the client's control-message table now holds 64 entries so reserved IDs cannot crowd out DVR, Quick Suspend and Party Audio. Party Audio and link-notice subscriptions are enforced against what the handshake offered.
- **Internet rendezvous privacy:** DHT record keys now rotate hourly with the record target (bucketed derivation from the paired secret), dual-published alongside the legacy static key until a future release drops it — legacy copies remain linkable by that static key until then, and this release does not claim cross-window unlinkability while both are published. Wake-relay records follow the same rotation.
- **Encoder/congestion internals:** encoder output is now also collected from the capture wait (event-driven paths; polling encoders keep the plain wait), bitrate increases coalesce at 5%/250 ms with immediate decreases and latched refusals on both AMF and NVENC, and the pacer's line-rate bypass threshold moved from 80% to 95% of measured link speed.
- **Liveness:** wedged teardowns are reaped by age with the session machine settling through the existing guard drop; the supervisor watches the session journal heartbeat only in active states and caps restarts at five per five minutes across all failure kinds; clipboard staging sweeps are age-gated so concurrent session creation cannot delete a fresh sibling directory.
- **Build and review hygiene:** architecture baselines are now content-pinned per line (rotation-proof), Nightjar platform CI runs on pull requests without publishing, every client release leg pins Rust 1.98.1, shader headers are verified against regeneration on non-PR runs, and the release tool suites fail loudly instead of skipping when their modules cannot import.

</details>

**Tested.** CI's full Rust suite (7,715 tests) and the full local gate passed on this code, as did `rust\build.ps1`. The packaged build passed the h264/hevc streams and all protocol checks, and the short soak's HEVC-120 case (0 long intervals, interval p99 8.8 ms); where one integrated GPU did capture, encode and decode, that same case showed frame gaps on this release and on 7.8.5 alike (alternating A/B runs). NVIDIA NVENC changes passed CI compilation and unit tests.

## New in 7.8.5

Rubylight 7.8.5 hardens setup and driver handling — commands keep their timeouts, uninstall refuses to delete under a running service, driver setup waits its turn — keeps a wedged virtual display driver from hanging the host, and closes three console-token scoping holes.

#### Fixes

- **Setup commands keep their timeout.** When a driver script's helper keeps the output pipe open, setup now returns the timeout error instead of waiting forever.
- **Uninstall no longer deletes under a running service.** If the Rubylight service cannot be stopped, uninstall stops with an explanation and leaves the installation intact instead of deleting files around a service that then restarts.
- **Driver setup waits its turn.** When another setup is already installing drivers, driver setup now skips with a note for the service's next repair pass instead of running the scripts unlocked at the same time.
- **A stuck virtual display driver times out cleanly.** A control request to a wedged display driver now reports a timeout instead of hanging the host's capture thread.
- **Virtual display GPU priority matches the rest of the host (#263).** The D3D11 virtual display path no longer forces realtime GPU priority (7) on NVIDIA adapters — the gate the other paths already had, missed at this call site — and its workers notice a removed GPU right away instead of freezing on a still image while the host sees a live heartbeat.
- **Update recovery restores what it can.** When an interrupted update is rolled back at service start, one file that cannot be put back no longer blocks every file after it.
- **Scoped console tokens stay in their lane.** A token granted only the support-bundle download can no longer add the crash memory dump, device secrets (Internet Play rendezvous and WebRTC) no longer appear in the client list, and a token can no longer probe arbitrary file paths through the Lossless Scaling status check.
- **The privacy curtain belongs to the player.** Toggling the physical monitors' privacy curtain now requires the device running the game (either of its screens) or Host control, instead of any paired device with Launch permission.

**Tested.** Full local gate (`tools\dev.ps1 check`) passed: host, app, web, service, release-py, generated-docs and arch-check (two timing-sensitive client tests flake under the parallel local gate and pass in isolation; they document this themselves). An independent review of the whole 7.8.4..7.8.5 range was run before release; its findings are fixed in this release. Release candidate `7.8.5-rc.35` passed the `h264`, `hevc`, `av1`, `hevc-vrr`, `hevc-recovery`, `hevc-behind`, `hevc-120`, `hevc-warp` and `pyrowave` streams and the protocol checks. `pyrowave-hdr-444` was not validated: it needs Windows HDR turned on, which was off (the receiver decoded no frames, as it also did for 7.8.4), so it is recorded as skipped. The virtual-display GPU-priority change (#263) still wants a retest on the reporter's RTX 5090 setup.

## New in 7.8.4

Rubylight 7.8.4 lets driver repair run after signing out of Windows mid-stream (#258).

#### Fixes

- **Driver repair after signing out mid-stream (#258).** `--repair-drivers` no longer refuses with "the host is running but does not answer" when the only host left is a stuck process in a Windows session that was already signed out; it repairs the virtual display driver anyway.
- **Virtual displays in mixed D3D11/D3D12 modes keep their GPU device.** With the opt-in **D3D12 copy-queue virtual display** on for some displays and off for others on the same GPU, starting or reassigning one no longer drops the other's in-use device and re-creates it each time.

**Tested.** Reviewed once by Claude Opus 5.5 before release; its findings are fixed in this release. Automated checks passed locally: `butterpollo-setup` (`221` tests, including signed-out and disconnected-session cases), `rubylight-vdisplay` WDK build, tests (`51`) and clippy, `butterpollo-setup` and `butterpollo-win-display` clippy (`-D warnings`), and `cargo fmt -- --check`. The repair was not run against a real sign-out, the D3D11/D3D12 mixed-mode device pool was not run on a 24H2 machine, and no hardware stream check was run for this release.

## New in 7.8.3

Rubylight 7.8.3 fixes the 4K HDR virtual display slowdown on RX 9070 XT (#256) by returning `rubylight-vdisplay` to the D3D11 swap chain by default and making the Windows 11 24H2+ D3D12 copy-queue swap chain an opt-in setting.

#### Fixes

- **4K HDR virtual display encoding slowdown on RX 9070 XT (#256):** Returned `rubylight-vdisplay` to the IddCx 1.10 D3D11 swap chain by default after controlled 4-arm A/B testing (4K60 HEVC Main10 HDR) isolated the ~4× encode and colour-conversion slowdown (`~19 ms → ~5 ms` encode, `~1.7 ms → ~0.25 ms` colour conversion) to the IddCx 1.11 D3D12 copy-queue path rather than GPU priority. Users who set `RLVD_FORCE_D3D11=1` as a workaround can remove it after updating.
- **Opt-in D3D12 copy-queue virtual display toggle:** Added **D3D12 copy-queue virtual display** (`virtual_display_d3d12`, off by default under **Settings → Display → Streamed display**, overridable per app or device) for Windows 11 24H2+ setups that want to opt back into the IddCx 1.11 D3D12 Copy Engine swap chain without reinstalling or restarting the driver.

<details>
<summary>Under the hood</summary>

- **Per-monitor D3D11/D3D12 swap-chain selection:** Added `CAP_D3D12_SWAP_CHAIN` (`1 << 6`) and `ADD_FLAG_D3D12` (`1 << 1`) to `rubylight-vdisplay-proto` (keeping `PROTOCOL_VERSION = 1` compatible with older drivers), defaulted `rubylight-vdisplay` to D3D11 while honoring per-monitor `ADD_FLAG_D3D12` and `RLVD_FORCE_D3D12=1` (`RLVD_FORCE_D3D11=1` still overrides everything to D3D11), and keyed `DEVICE_POOL` by `(render_luid, use_d3d12)` with idle opposite-mode eviction. Wired `virtual_display_d3d12` into both normal stream and remote-monitor `VirtualOptions` (including recovery) gated on `Control::supports_d3d12_swap_chain()`.

</details>

**Tested.** Automated checks passed on this release's code: host Rust suite (`7,521` of `7,522` tests locally; the remaining `butterpollo-win-io` window-enumeration test times out on the hidden test desktop and is unrelated, and CI's full `7,593` run passed), `rubylight-vdisplay` WDK build, tests and clippy (`-D warnings`), host `clippy --all-targets -- -D warnings`, `cargo fmt -- --check`, web console (`svelte-check`, node tests, production build), `rust/release` (`382/382`), `tools` (`233/233`), `arch_check`, `code_map`, `i18n`, and `generated_docs`. Release candidate `7.8.3-rc.2` passed the `h264`, `hevc`, `av1`, `hevc-vrr`, `hevc-recovery`, `hevc-behind`, `hevc-120`, `hevc-warp` and `pyrowave` streams and all 4 protocol checks. `pyrowave-hdr-444` was not validated: it needs Windows HDR turned on, which was off (the receiver decoded no frames, as it also did for 7.8.2), so `VALIDATION.json` is not attached. The RX 9070 XT fix itself is based on the reporter's A/B logs.

## New in 7.8.2

Rubylight 7.8.2 fixes the 4K HDR capture, colour-conversion, and encoding slowdown introduced in 7.7.0 on AMD GPUs (#256) by returning AMD GPU scheduling to high priority by default and making realtime GPU priority an opt-in setting.

#### Fixes

- **AMD 4K HDR capture and encoding slowdown (#256):** Returned AMD host GPU scheduling and compute queues to high priority by default (matching 7.4.2 while keeping the D3D12 copy-engine virtual display) so realtime preemption does not slow 4K HDR capture, colour conversion, and encoding on RDNA 4 / Adrenalin 26.11.2.
- **Opt-in AMD realtime GPU priority toggle:** Added **Realtime GPU priority** (`amd_realtime_gpu_priority`, off by default under **Settings → Picture → AMD AMF**, overridable per app or device) for AMD setups that want to opt back into realtime scheduling.

<details>
<summary>Under the hood</summary>

- **GPU priority & compute queue cache:** Gated AMD WDDM `REALTIME` (class 5), D3D12 `GLOBAL_REALTIME` compute/handoff queues (`10000`), and PyroWave Vulkan `VK_QUEUE_GLOBAL_PRIORITY_REALTIME` behind `amd_realtime_gpu_priority` (default `false`, keeping AMD at `HIGH` class 4 / priority `100` while preserving `nvenc_realtime_hags` on NVIDIA). Keyed `Compute`'s shared device cache by `(luid.LowPart, luid.HighPart, wants_realtime)` so per-app/device overrides never reuse a mismatched queue, forwarded `amd_realtime_gpu_priority` into WGC helper config, and queried real `WDDM_2_7_CAPS` `hags` state in AMD GPU scheduling logs.

</details>

## New in 7.8.1

Rubylight 7.8.1 restores realtime GPU scheduling for NVIDIA hosts under HAGS (#255), fixes AV1 10-bit packed 4:4:4 startup on NVENC (#253), repairs Frame Warp 2 axis calibration and DualSense rumble stops (#252), and resolves wired pacing, IPv6 LAN detection, HDR color, capture memory, and console override bugs.

#### What's new

- **NVIDIA HAGS realtime GPU priority toggle (#255):** Restored realtime GPU process priority on NVIDIA under Hardware-Accelerated GPU Scheduling by default (`nvenc_realtime_hags`, under **Settings → Picture → NVIDIA NVENC**) to eliminate frame-generation stutters while keeping D3D12 compute and virtual-display queues at high priority. Turn it off if realtime priority starves games on a virtualized or sensitive setup (#249).

#### Fixes

- **NVIDIA AV1 10-bit packed 4:4:4 fallback (#253):** Preserved the packed 4:4:4 flag during NVENC AV1 10-bit setup so sessions stay on 10-bit P010 input instead of failing the startup probe and falling back to HEVC, and matched D3D12 8→10-bit AV1 conversion constants to the 8-bit NV12 input surface.
- **Frame Warp 2 calibration and cursor confidence:** Right-stick and gyro axes now calibrate independently instead of copying horizontal gain onto vertical pitch, blank/all-transparent game cursors and center-recentering mouse-look no longer pin camera confidence to zero, and optical flow reads the pre-RTX capture surface.
- **DualSense latched vibration and feedback spam (#252):** Fixed virtual DualSense controllers staying stuck vibrating after unflagged zero-motor or haptics-deselect stop packets, and cleared PlayStation feedback state after delivery instead of re-sending stale packets at 250 Hz.
- **Wired packet pacing and IPv6 LAN detection (#254):** On-link Global Unicast IPv6 LAN peers now classify as LAN (excluding PPPoE/VPN/tunnel default routes), setting `packet_pacing = off` disables keyframe loss pacing as well, wired line-rate bypass matches the 80% ceiling, and adaptive bitrate requires at least three loss frames before latching the encoder floor upward.
- **HDR, Dolby Vision, and AMF/TrueHDR color safety:** Dolby Vision Profile 10.1 (AV1) RPU writer emits full-range matrices for full-range streams, AMF sets explicit matrix coefficients across H.264/HEVC/AV1, non-finite FP16 scRGB pixels are clamped before filters, and TrueHDR drains D3D11 work on teardown.
- **Capture pacing, VRAM leak, display recovery, and host stability (#144, #195):** Added sub-millisecond wakeup with QPC spin for high-refresh capture pacing, raised monitor EDID cache TTL from 1 s to 60 s, freed WGC source textures across display switches, locked display-recovery reads with 100 mHz fractional-refresh tolerance, removed the 5 s `SPIF_SENDCHANGE` broadcast stall on ENet input, and ensured parked virtual controllers wake the grace-period sweep.
- **Audio, DVR, co-op, pairing, and console overrides:** Raised Party Audio voice ring capacity to 4096 samples for 32 ms Dolby packets, truncated long DVR clip IDs before adding `-recovered`, stopped active co-op sessions cleanly on host shutdown, closed pairing 3-strike lockout bypasses on timed-out or abandoned handshakes, fixed saving `frame_limiter_enable` (`auto`/`always`) in device/app overrides, and surfaced all host-mapped app overrides in the console cascade preview.

<details>
<summary>Under the hood</summary>

- **Capture, driver & input:** Cleared WGC `source_textures` via `forget_source_textures()` on handoff, implemented 600 µs wake-lead + QPC spin in `Timer::until_precise`, extracted a refcounted `ProcessPriorityScope` so controller-only and mic-only sessions also hold `HIGH_PRIORITY_CLASS` and disable Windows 11 power throttling, forwarded `nvenc_realtime_hags` into the WGC helper config, validated `SetFrameRingRequest` and `SetFenceRingRequest` against `INVALID_HANDLE_VALUE` and duplicate handles in `rubylight-vdisplay-proto`, and added `Pool::has_entries()` for ENet `can_idle_park`.
- **Network, WebRTC & Traverse:** Routed on-link IPv6 LAN detection through `routed_same_link` (requiring non-zero prefix length and non-tunnel/PPP/virtual/cellular interface), aligned `network_pacing::is_line_rate` to `4/5`, added `LinkRate::delivered_with_window` (`frames >= 3`), guarded Traverse `Reliable::handle` against stale ACKs with atomic `QueuedData::release` and `MAX_CONNECTIONS` caps, expired WebRTC TWCC fallback after 10 s, and excluded `VIDEO_RTX_PT` from `frame_wire_bytes`.
- **Frame Warp 2 & colour:** Kept `rls`/`rls_joint`/`calibrate` pitch gain independent (`0.0` until Y excitation locks), added `Cursor::all_transparent` and `SetCursorPos` recenter oscillation pinning in `Confidence`, updated `frame_warp_accuracy.py` to recover FW2 `lens_homography` angles, fed `raw_image` to `FrameWarpGpu` with a one-shot `can_read` warning, and clamped `NaN`/`±Inf` in `color.hlsl` and `rtx_video.hlsl`.

</details>

**Tested.** Automated checks passed on this release's commit (`b49a4349e8`): host Rust suite (`7,591` tests across all host crates and Nightjar interop), `rubylight-vdisplay` WDK build, host `clippy --workspace --all-targets -- -D warnings`, `cargo fmt -- --check`, web console (`svelte-check`, unit tests, production build), `rust/release` (`382/382`), `arch_check`, `code_map`, and `Developer workflow checks`. Signed installer upgrade, display self-test as `SYSTEM`, all 10 hardware streams (`h264`, `hevc`, `av1`, `hevc-vrr`, `hevc-recovery`, `hevc-behind`, `hevc-120`, `hevc-warp`, `pyrowave`, `pyrowave-hdr-444`), and all 4 protocol checks passed (`VALIDATION.json` attached). NVIDIA NVENC changes (`#253`, `#255`) passed CI compilation, unit tests, and NVIDIA component checks.

## New in 7.8.0

Rubylight 7.8.0 adds Pointer Lock relative mouse input for browser streams, serves local Steam wide hero artwork for Nightjar's redesigned game pages and home stage, cuts reconnect and session-switch delays by keeping virtual audio and display state warm, tightens GPU memory usage, smooths Fixed Grid pacing, and hardens high-bitrate GF(2^16) streaming, direct-UDP input, and mid-stream shutdown display recovery.

#### What's new

- **Pointer Lock and relative mouse motion in browser streams (#250):** The Play page, console Stream page, and keyboard-and-mouse Guest streams now include a **Lock mouse** toggle using browser Pointer Lock (with unadjusted raw movement when supported) for FPS and 3D camera control. Cursors stay hidden while locked, touch/pen input stays absolute, and unlocking via `Esc`, `Ctrl+Alt+Shift+Z`, or the stream menu releases held keys and buttons cleanly.
- **Local Steam wide hero artwork for Nightjar:** Steam sync now indexes local `library_hero` and landscape header artwork from Steam's library cache (rejecting network and reparse paths), advertises it under `artwork.hero` in `/library`, and serves it on `/appasset?AssetType=3` (and `AssetType=1`) so Nightjar clients get sharp widescreen hero backgrounds automatically with no external API keys.
- **Faster reconnects and session switches:** Virtual speakers keep their 48 kHz mix format across teardown instead of triggering a slow Windows format rollback, idle audio routes stay warm through the configured revert grace window, and resuming a paused virtual display skips redundant topology, mode, and DPI changes when the display already matches the target state.

#### Fixes

- **Fixed Grid frame pacing (#144):** Tracks frame readiness directly and smoothly slews grid phase after refresh-step or acquisition drift instead of resetting into unpaced immediate dispatch on 480 Hz virtual displays and fractional frame rates.
- **NVIDIA HAGS scheduling, lower GPU memory usage, and cleaner teardown (#249):** Kept NVIDIA hosts on `HIGH` GPU process scheduling when Windows Hardware-Accelerated GPU Scheduling (HAGS) is enabled and on `HIGH` D3D12 compute, PyroWave Vulkan, and virtual display swap-chain priority instead of `REALTIME`/`GLOBAL_REALTIME` so encoding and capture do not preempt 3D game rendering (AMD hosts keep realtime scheduling). Also tightened capture and compute texture pools, cleared stale Windows Graphics Capture source surfaces on resize and close, freed stopped dynamic-HDR stats buffers once in-flight work finishes, right-sized NVENC D3D12 bitstream readback buffers, eliminated a teardown wait after fatal async output errors, and fixed NVIDIA codec refusal logs to report NVENC instead of AMF.
- **Packed 4:4:4 refusal fallback on high-refresh streams (nightjar#331):** RTSP `ANNOUNCE` refusals when packed 4:4:4 exceeds encoder throughput (such as 1440p240 HEVC on RX 6700 XT) now return `400 Packed 4:4:4 unavailable` instead of a generic `400 Bad Request`, so Nightjar automatically falls back and starts the stream in standard 4:2:0 without failing the connection.
- **Display restore on mid-stream shutdown and power actions:** Shutting down or signing out of Windows mid-stream now waits briefly for active streams to stop and virtual displays to disconnect before Windows tears down the desktop, **Sleep / Restart / Shut down PC** waits for post-stream display restoration to settle, and **Advanced → Troubleshoot → Displays** clarifies that the saved layout is for manual recovery.
- **GF(2^16) large-frame streaming stability and pacing:** Fixed a host crash on GF(2^16) frames spanning more than four FEC blocks with early-block sending, kept per-block send-loss recovery across all 16 blocks, lifted legacy four-block keyframe clamps and unnecessary scene-cut re-encodes on GF(2^16) streams, accounted for full GF(2^16) parity in wire-rate pacing, and pre-recorded early-block frames so mid-frame client FEC feedback reaches link-rate adaptation.
- **Parallel packetizer and virtual display D3D12 copy safety:** Fixed a stack lifetime bug and worker-spawn hang in the parallel FEC/encryption worker pool, made unexpected video packetizer or sender failures wake the stream cleanly, kept D3D12 virtual display copy textures alive until in-flight copies complete, and fixed a fence-signaling error path that could stall teardown for 1.5 s.
- **Direct-UDP input ordering and disconnect cleanup:** Partitioned direct-UDP sequence tracking by input stream and controller slot so gyro, touchpad, and multi-controller updates cannot drop each other, added transition-aware fencing when reliable releases overtake delayed UDP packets, and cleared direct-input state immediately on peer disconnect and reconnect.
- **Virtual display refresh documentation (#248):** Documented all five accepted `virtual_display_refresh` values (`legacy`, `enabled`, `480hz`, `vrr`, `disabled`) and updated invalid-value warnings to list valid options and note that arbitrary Hz strings such as `120hz` are unsupported.

<details>
<summary>Under the hood</summary>

- **Packetizer, GF(2^16), and WebRTC:** Raised `InlineBlocks` and `SendLoss` from 4 to 16 blocks (`fec_gf16::MAX_BLOCKS`), moved `packet::parallel` completion state onto the `'static` pool with actual spawned worker counts and inline fallback, added RAII `FinishOnDrop` guards on `video-packetize` and `video-send`, made `video_frame_wire_rate_bps` and `WireBudget` GF(2^16)-aware, and added a bounded `DatagramPool` recycling incoming WebRTC UDP buffers between `receive_loop` and `media_loop`.
- **Direct-UDP (`RLIN` v1) & capture/driver:** Keyed `ReplayGuard` by `(StreamKey, slot)`, added `StreamFences` tracking non-zero axis transitions (`lt/rt/ls/rs`), gyro parks, and touchpad ends with a 20 ms fence, evicted peers immediately in `direct_input.remove(peer.id())`, scoped WDDM `REALTIME` (under HAGS), D3D12 `GLOBAL_REALTIME` compute, PyroWave `VK_QUEUE_GLOBAL_PRIORITY_REALTIME`, and `rubylight-vdisplay` realtime swap-chain priority to AMD while keeping NVIDIA at `HIGH`, kept `"Packed 4:4:4 unavailable"` on RTSP `ANNOUNCE` packed refusals, retained per-command-list `ID3D12Resource` refs in `rubylight-vdisplay` until GPU fence completion with unconditional teardown drains, lowered `OPENED_CACHE_CAPACITY` (`64 → 16` + idle eviction) and `GPU_SNAPSHOT_CAPACITY` (`8 → 4`), bounded NVENC D3D12 `Converter::set_max_targets` and 64 KiB-aligned `READBACK` buffers (`max(8x 1-frame, 2x VBV)` clamped to 2–8 MiB), and aligned `Grid` pacing on a 32-frame `raw_image.acquired` signed-slack ring targeting `p05_slack = min(0.75 ms, period/16)`.

</details>

**Tested.** Automated checks passed on this release's code: host Rust suite (`7,588+` tests across all host crates and Nightjar interop), `rubylight-vdisplay` WDK build and clippy (`-D warnings`), host `clippy --all-targets -- -D warnings`, `cargo fmt -- --check`, web console (`svelte-check`, `676` node tests, production build), `rust/release` (`94/94`), `tools` (`62/62`), `arch_check`, `code_map`, `i18n`, and `generated_docs`. Hardware stream and protocol checks (`h264`, `hevc`, `av1`, `hevc-vrr`, `hevc-recovery`, `hevc-behind`, `hevc-120`, `hevc-warp`, `pyrowave`, `pyrowave-hdr-444`, and protocol suite) passed.

## New in 7.7.1

Rubylight 7.7.1 adds the host side of the direct-UDP continuous input fast path for Nightjar 7.7.1+ and fixes Windows Graphics Capture falling back to Desktop Duplication during virtual display mode switches.

#### What's new

- **Direct-UDP continuous input fast path:** Accepts AES-128-GCM authenticated mouse motion, analog stick/trigger updates, active gyro/accelerometer, and touchpad moves directly on the existing control UDP port outside ENet with zero extra ports or firewall rules. Button presses, keyboard input, neutral-stick returns, and stock Moonlight clients continue to use reliable ENet automatically.

#### Fixes

- **WGC virtual display transition recovery (#247):** Windows Graphics Capture now briefly retries transient `E_INVALIDARG` errors while a virtual display is switching modes instead of falling back to Desktop Duplication for the rest of the session.

<details>
<summary>Under the hood</summary>

- **Direct-UDP receiver (`RLIN` v1, `a=x-rl-direct-input:1`):** Intercepts `0x0FFE` pre-ENet datagrams in `ControlSocket::receive`, resolves roamed peers via `Roaming::peer_of`, authenticates and decrypts using a cached `PacketSealer` key derived from `rikey` with a 64-packet replay window and strict monotonicity for superseding state, and drains decrypted payloads ahead of each ENet event so input arrival order is preserved within every control-loop pass.

</details>

**Tested.** Automated checks passed on this release's code: `Rubylight Windows` CI (all 7,553 host, driver, and Nightjar interop tests), `clippy -D warnings`, `cargo fmt`, `arch_check`, `code_map`, and `i18n` checks.

## New in 7.7.0

Rubylight 7.7.0 is a ground-up host performance release built for high-refresh, high-bitrate streaming while your GPU is pinned at 99% in real games. A new dual-mode IddCx 1.11 D3D12 copy-engine virtual display driver, realtime GPU scheduling on AMD and NVIDIA, parallel AVX-512/AVX2 FEC and encryption with single-buffer UDP GSO, realtime Vulkan PyroWave, and NVENC SDK 13.0 tuning push loaded 1440p120 HEVC from 77 fps to a locked 118–119 fps, cut encode p99 latency by up to 63%, drop 240 Hz capture to 30 µs, and double encrypted high-bitrate packetization speed.

#### Measured gains (7.6.0 → 7.7.0, release ABBA)

| Workload | 7.6.0 | 7.7.0 | Gain |
| --- | --- | --- | --- |
| **1440p120 HEVC 150 Mbps, 99% GPU load** (VDD `idd-push`) | 77.2 fps · 35.6 ms enc p99 · 37.8 ms present→send p99 | **117.8–119.3 fps** · **13.1–13.6 ms** enc p99 · **17.1–17.7 ms** present→send p99 | **+54% FPS, -62% enc p99** |
| **4K120 HEVC 200 Mbps, 99% GPU load** (VDD `idd-push`) | 96.6 fps · 17.1 ms convert p99 · 24.2 ms enc p99 | **97.8–115.4 fps** · **5.7–6.2 ms** convert p99 · **15.9–17.0 ms** enc p99 | **-65% convert p99, -32% enc p99** |
| **1440p240 AV1 200 Mbps, 99% GPU load** (VDD `idd-push`) | 91.6 fps · 35.2 ms enc p99 · 36.1 ms present→send p99 | **131.3–144.4 fps** · **13.0–14.0 ms** enc p99 · **13.5–15.3 ms** present→send p99 | **+43–58% FPS, -62% enc p99** |
| **1440p240 HEVC 250 Mbps idle + noise** (VDD `idd-push`) | 0.07 ms capture mean (0.12 ms p99) | **0.03 ms** capture mean (**0.06 ms** p99) | **-57% capture (30 µs)** |
| **1440p120 PyroWave 2 Gbps + noise** (WGC) | 0.14 ms packetize · 20.8–21.4 ms e2e p99 | **0.11 ms** packetize · **19.8–20.5 ms** e2e p99 | **-21% packetize, ~1 ms lower e2e p99** |
| **1080p120 HEVC 80 Mbps** | 0.10 ms cap · 0.17 ms pkt (idle) / 0.13 ms cap · 97.8 game fps (loaded) | **0.06 ms** cap · **0.01 ms** pkt (idle) / **0.09 ms** cap · **99.2** game fps (loaded) | **-40% cap, -94% pkt, faster game FPS** |
| **576-shard encrypted FEC + AEAD** (`packetize_bench`) | 617.1 µs (laptop CPU) | **447.5 µs** (laptop CPU) / **-51.4%** (desktop CPU) | **-27.5% (laptop CPU) / 2.06× (desktop CPU)** |

Full methodology, isolated driver-vs-host ABBA legs, and 60-second 10-bit FP16 HDR + HDR10+ load soak numbers are in [PERFORMANCE.md](PERFORMANCE.md#december-8-enthusiast-host-performance-d3d12-copy-engine-vdd-amd-realtime-priority-parallel-transport-pyrowave-and-nvenc-sdk-130).

#### What's new

- **Dedicated D3D12 Copy Engine virtual display (`rubylight-vdisplay`):** On Windows 11 24H2 and newer, Rubylight's virtual display driver now acquires DWM frames through IddCx 1.11 and copies them into the shared frame ring on the GPU's hardware Copy Engine instead of fighting your game on the 3D shader queue. Windows 10 and Windows 11 23H2 fall back automatically to IddCx 1.10 D3D11 with no user setup.
- **Realtime GPU priority on AMD and NVIDIA, plus event-driven capture:** Both AMD Radeon and NVIDIA hosts now request `REALTIME` GPU process priority and `GLOBAL_REALTIME` D3D12 compute conversion priority (with automatic `HIGH` fallback), paired with event-driven `idd-push` waits, `Priority::input()` capture and output workers, and lazy D3D11 cursor SRVs. Verified across 99%-GPU-load runs and 60-second 10-bit FP16 HDR + HDR10+ soaks with zero hangs.
- **High-throughput parallel FEC, encryption, and multi-Gbps UDP GSO:** Replaced pure-Rust ChaCha20-Poly1305 with `ring` (AVX2/AVX-512), added register-accumulated AVX-512+GFNI and AVX2+GFNI Cauchy parity kernels with a persistent lazy worker pool for large frames and parallel AEAD sealing, packed packets into pooled contiguous slabs for single-buffer UDP GSO, raised the default socket send-buffer ceiling to 32 MiB, and enabled client-link pacing adaptation by default.
- **PyroWave realtime Vulkan priority and adaptive overlap:** PyroWave now requests `VK_QUEUE_GLOBAL_PRIORITY_REALTIME` (granted natively in our tests), scales pipeline depth from 1 to 2 for high-refresh (`>= 180 Hz`), `>= 4K100`, or `>= 1.5 Gbps` streams while keeping depth 1 in **Lowest latency**, and rewrites repeat-frame sequence numbers in a single pass.
- **NVENC SDK 13.0 low-latency and multi-engine tuning:** **Lowest latency** now turns off two-pass and spatial AQ to avoid SM/CUDA contention alongside loaded games (**Balanced** and **Reference** keep both), **Automatic** split encoding engages at `500 Mpix/s` (`1440p144–360`, `4K120–240`) with 3-engine Blackwell scaling, 10-bit SDR AV1 uses hardware 8→10-bit NV12 input on API 12.2+ (falling back to P010 on older drivers), D3D11 async sessions extract bitstreams on a dedicated `nvenc-output` thread, and 10-bit 4:4:4 sessions retain the CUDA primary context across rebuilds.

<details>
<summary>Under the hood</summary>

- **Virtual display driver & capture:** `rubylight-vdisplay` links the pinned WDK `10.0.28000.2526` IddCx 1.11 stub while keeping `IddMinimumVersionRequired = 10`, probes `IddCxIsVersionAvailable(1.11)` at runtime (`RLVD_FORCE_D3D11=1` forces D3D11 for A/B testing), uses 8 pooled barrier-free `D3D12_COMMAND_LIST_TYPE_COPY` command lists, opts `WUDFHost` out of EcoQoS and timer coalescing, removes 500 ms periodic retained-frame copies, and runs `rlvd-cursor` at elevated priority while suppressing hidden-to-hidden wake spam. Host `idd-push` expands default ring slots `6 → 8`, releases completed compute targets before picking the next slot, and uses `event_driven_wait_interval` instead of 500 µs polling.
- **Transport, FEC, and pacing:** Added `packet::parallel` lazy worker pool, `packet::slab::PacketSlab` / `SlabPool`, single-`WSABUF` `UdpBatchSender` GSO, 256-byte AVX-512+GFNI and 64-byte AVX2+GFNI register-accumulated Cauchy tiles with balanced 4-row parallel stripes, GF(2¹⁶) pipelined multi-block planning (`TARGET_BLOCK_DATA_SHARDS = 512`) with `early::send_gf16`, `SendBuffer::fit` on conventional video, `is_line_rate` hardware pacing bypass, cached ChaCha20 session keys, lock-free atomic `Session::stream_mode()`, and larger `frame_pool` retention bounds (64 KiB–64 MiB, 8 buffers).
- **Encoders:** Raised `amf-output` pooled headroom `128 → 768 B` for Dolby Vision Profile 8.4 splicing without reallocation, dropped redundant `LowLatencyInternal`/`Av1EncodingLatencyMode` writes on AMF ULL, added `nvenc/output_thread.rs` (`enableEncodeAsync == 1` D3D11 off-thread `completionEvent` wait + WC bitstream copy while keeping unmap/DPB/reconfigure/teardown on the session thread), wired `cuDevicePrimaryCtxRetain`/`cuDevicePrimaryCtxRelease_v2` with `cuCtxCreate_v2` fallback, and fixed `ensure_d3d12_overlap` timeout and `backlog_limit()`.

</details>

**Tested.** Automated checks passed on this release's code: `cargo fmt`, `clippy --all-targets -- -D warnings` across all 15 host crates and the `rubylight-vdisplay` WDK workspace (`49/49` driver tests), host Rust test suites (`7,138+` passed), `rust/release` (`test_release.py` and 13 release Python suites), `tools` Python suites, `i18n`, `arch_check`, `code_map`, and `generated_docs`. Hardware validation results (`VALIDATION.json` and `REAL-CLIENT.json`) are attached after the release build completes.

## New in 7.6.0

Rubylight 7.6.0 adds opt-in Steam non-Steam shortcut sync, updates Epic Games library discovery for Epic Games Launcher 0.129+, aligns Fixed Grid pacing phase to steady capture updates, and fixes Launch Curtain splash handoffs, Remote Desktop keyboard and mouse input, and adaptive bitrate recovery after sustained Wi-Fi RTT shifts.

#### What's new

- **Sync non-Steam shortcuts from Steam (#245):** Added an opt-in **Include non-Steam shortcuts** toggle under Steam options to import visible non-Steam shortcuts from Steam, launch them through Steam's game URI, and pick up custom Steam grid art or local icon images.
- **Epic Games library sync on Epic Games Launcher 0.129+ (#235):** Added support for the new per-user Epic Games Launcher manifest format alongside legacy manifests so installed Epic games stay discovered after updating the launcher, and kept synced entries intact while Windows is at the sign-in screen.

#### Fixes

- **Lower capture wait in Fixed Grid pacing (#144):** Fixed Grid frame pacing now aligns its slot phase behind steady capture updates (such as 60, 120, or 240 Hz output) instead of holding every frame for an arbitrary startup offset. Variable-rate sources keep the exact stream period, client Phase Lock still takes priority when active, and default arrival pacing is unchanged.
- **Launch Curtain lifting early during splash-to-game transitions (nightjar#258):** Read the foreground window and its bounds together so focus shifts between splash and game windows no longer count as a fullscreen frame, and reset the splash settle timer when an earlier splash closes before the game window opens.
- **Keyboard and mouse input missing in Remote Desktop sessions (#244):** When Rubylight runs inside a Remote Desktop or non-console Windows session, it now skips console-bound virtual keyboard, mouse, and touchpad devices and injects input directly into the active session without raising a missing-driver warning.
- **Bitrate recovery after sustained Wi-Fi power-save RTT shifts:** When a stream stays healthy at full bitrate with no standing queue after a sustained 30-second resting RTT shift (such as Wi-Fi scheduled power-save or a band switch), adaptive bitrate re-baselines its minimum RTT so calm-picture cuts stay held and recovery probes after a later dip are not permanently blocked.

<details>
<summary>Under the hood</summary>

- **Steam & Epic sync:** `steam_include_shortcuts` reads `userdata/*/config/shortcuts.vdf`, computes 64-bit `steam://rungameid/` launch IDs without querying Steam's store CDN, and skips deletion if `shortcuts.vdf` cannot be read. Epic sync reads `com.epicgames.eglv2\installations.jsonl` alongside legacy `.item` manifests, isolates malformed JSONL lines so valid entries stay discovered, and protects synced `eglv2` games while Windows is at the sign-in screen even on upgraded installs with legacy manifests.
- **Pacing, link rate, input, and security hardening:** `frame_pacing = grid` smoothly pulls its slot anchor behind steady WGC arrivals; `LinkRate` updates `minimum_rtt` to `RttFloor::floor()` once `FLOOR_REBASELINE_BUCKETS` (20 buckets) span nearly the 30 s window in `State::Full` with no standing queue. Kept AMF's confirming IDR deadline anchored under repeated RFIs, synced `adaptive_pacing_on_loss` and `keyframe_loss` across LAN/WAN roaming, removed per-pass allocations on the 1 kHz gamepad path, enforced view-only `invited_view` launch checks under `launch_transition`, and hardened Steam/artwork/icon reads against reparse points, cross-user disclosure, and oversized WIC image decodes.

</details>

**Tested.** Automated checks passed on this release's code: `cargo fmt -- --check`, host and Nightjar workspace `clippy -D warnings`, full modified host (`butterpollo-media-policy`, `butterpollo-session`, `butterpollo-win-io`, `butterpollo-win-graphics`, `butterpollo-stream`, `butterpollo-web`), Nightjar Rust, Android unit, `rust/release/test_release.py` (`136/136`), `arch_check`, `code_map`, and CI `test_ci.py` (`20/20`) suites. Hardware validation results (`VALIDATION.json` and `REAL-CLIENT.json`) are attached after the release build completes.

## New in 7.5.1

Rubylight 7.5.1 improves stock Moonlight client compatibility, input latency, automatic bitrate and error-correction adaptation, and network reliability across LAN, Wi-Fi, VPN, and remote connections.

#### Fixes

- **5.1 and 7.1 surround audio mapping and early startup audio:** Fixed normal-quality 5.1 and 7.1 Opus channel order and 7.1 surround coupling so rear, side, center, and LFE channels map accurately on stock Moonlight clients, smoothed audio trim transitions with a short fade-in, and matched authenticated early audio pings before RTSP PLAY finishes so startup audio is no longer missed.
- **Input latency, gyro, mouse right-hold, and keyboard compatibility:** Stopped high-rate mouse, gyro, and gamepad streams from blocking each other in the host control queue, raised the input replay window for 1000 Hz+ devices, fixed right-click hold and touch long-press ordering, kept Switch controller gyro and accelerometer events advertised, fixed NumLock and UTF-16 emoji or symbol input, and cut virtual gamepad poll latency from 8 ms to 4 ms.
- **Stock Moonlight pairing, launch, and RTSP compatibility:** Accepted 2048-to-8192-bit RSA pairing keys, returned pairing-busy status properly when another device is mid-pair, handled two-step `PLAY` audio handshakes from older clients, allowed view-only devices to join an active stream cleanly, refined integer launch refresh rates (`60` to `59.94`, `120` to `119.88`, `144` to `143.98` Hz) without a second display mode switch, prevented redundant SDR HDR-mode packets on display metadata updates, clamped high encoder slice counts, fixed 8-bit Rec. 2020 color matrix selection, and pre-plugged stock controller slots before launch.
- **Automatic bitrate, adaptive FEC, and loss recovery for stock clients:** Added host-driven adaptive FEC that raises parity under sustained packet loss and steps back down once delivery clears, enabled long-term reference frame acknowledgment automatically for current stock Moonlight clients (clearing AMF confirming keyframes early once acknowledged), fixed periodic ping classification and stale-frame recovery detection in link-rate adaptation, and avoided unnecessary bitrate drops near the FEC threshold.
- **Control-channel responsiveness and WAN/VPN networking:** Switched the control channel to 8 Hz ENet pings with immediate ACK flushing after input injection and Windows voice QoS tagging, enabled burst pacing automatically for unmeasured remote stock clients, classified VPN uplinks by their underlying physical interface so Wi-Fi pacing stays active over VPNs, and fell back to individual UDP datagrams when Windows segmented send reports temporary socket backpressure.

<details>
<summary>Under the hood</summary>

- **Protocol, audio, and launch:** `OpusLayout` fixes 7.1 normal-quality channel coupling (`[0, 1, 6, 7, 2, 3, 4, 5]`) and legacy GFE wire `surround-params` (`642014235`, `85301623457`, and HQ `88001672345`), `Resampler::bound()` applies a 2 ms linear fade-in at trim boundaries, `pairing` accepts 2048–8192-bit RSA secrets and verifies authentication on `pairchallenge`, `rtsp_server` disambiguates unencrypted legacy RTSP, requires `SS_ENC_CONTROL_V2` under mandatory encryption, answers pre-GFE-3.22 `PLAY streamid=audio` idempotently, and clamps `videoEncoderSlicesPerFrame` to `16`. Early UDP pings match `sessions.pending` only via per-launch 16-byte `X-SS-Ping-Payload` (preserving CGNAT isolation), `DisplaySession` absorbs integer-to-fractional refresh refinement, and disabled `0x010e(0)` sends zeroed 27-byte payloads so DXGI display metadata changes while in SDR never re-trigger HDR mode switches.
- **Input pipeline:** Enlarged `REPLAY_WINDOW` from `4096` to `16384`, separated desktop HID and gamepad sub-stream coalescing in `queue_input` with strict click, button, and arrival barriers while keeping latest controller battery reports, batched gamepad dispatches outside `SEND_ORDER`, cached virtual screen bounds with half-up rounding, fixed UTF-16 surrogate pair key ordering, added `VK_NUMLOCK` to extended keys, kept `LI_FF_CONTROLLER_TOUCH_EVENTS` advertised for Switch virtual pads, skipped redundant per-packet touchpad queries, throttled cursor-vanish wake checks to 16 ms, and lowered `VhfInput` polling to 4 ms.
- **Automatic performance and networking:** `LinkRate` pre-records sent frames before block 0 leaves (with `window_gen` reconciliation across window rolls), promotes stale-block-0 clean `0x5502` and elevated-RTT `0x0301` recovery signals, avoids confirming probes on stale pings, and checks both sides of the 4-block FEC cliff in `WireBudget::encoder_kbps`. `HostAdaptiveFec` scales stock-client parity up to 50% on repeated unrecoverable frames and decays after 15 s of clean delivery. `Session::ltr_ack_enabled` auto-enables for stock AVC, HEVC, and AV1 streams with multi-reference support, and AMF cancels its 1 s confirming IDR once acknowledged. `rusty_enet` uses a 2 KiB stack conglomerate buffer, caps RTO at 2 s, decouples `resend_after_silence` from ping interval, and pairs with 125 ms control pings, qWAVE DSCP 56 voice QoS, 4 MiB PyroWave socket buffer floors, `WSAEWOULDBLOCK` GSO datagram fallback, IPv6/IPv4 VPN physical-uplink probing, and WAN `remote_unknown_link` pacing.

</details>

**Tested.** Automated checks passed on this release's code: `cargo fmt`, host and Nightjar workspace `clippy -D warnings`, full host and interop Rust test suites (`7,286` passed), full Nightjar protocol and desktop Rust test suites (`5,493` passed), `rust/release` (`382/382`), `arch_check`, and `code_map`.

## New in 7.5.0

Rubylight 7.5.0 adds per-game emulated controller override support for Nightjar and fixes hidden emulator windows, disappearing Local cursor pointers, DualSense speaker crackle, shared-keyboard co-op blocking, RTX HDR override precedence, reconnect audio stalls, launcher port checks, and USB/IP driver doctor false warnings, alongside host network latency improvements.

#### What's new

- **Per-game emulated controller overrides (nightjar#310):** Added the `GamepadOverrideVersion` capability and `rlGamepad` launch parameter so Nightjar can pick a virtual controller model per game (including Steam Controller), while letting live console edits win mid-stream.
- **Manual library sync diagnostics (#235):** Clicking **Sync now** in the library now logs a per-launcher summary (game counts and error counts) to `butterpollo.log` so zero-change scans are visible during troubleshooting.

#### Fixes

- **Emulators and direct apps launching with audio but no video (#239):** Fixed games imported from ROM folders, local folders, GOG, or Battle.net (such as Eden) receiving `SW_HIDE` in Windows startup info, which left their main window hidden behind the desktop. Direct launches are also tracked immediately by PID, and unmodified imported command lines keep literal `$` characters intact.
- **Local cursor disappearing after typing or display changes:** Absolute virtual-mouse moves and Local cursor opt-in now wake Windows' suppressed or typing-vanished cursor with zero pointer drift, and toggling Local cursor mid-stream on a static desktop triggers an immediate frame pass so the cursor shape and position arrive right away.
- **DualSense speaker audio crackling on high-pitched sounds and SFX tails (#242):** Drained in-flight USB/IP isochronous speaker transfers before interface teardown, flushed partial audio tails with a short fade-out instead of dropping them, woke the gamepad worker immediately when speaker audio is ready, and switched ENet waveform delivery to sequenced ordering with oldest-only queue eviction.
- **Host keyboard blocking guest keyboards in shared-keyboard co-op (#243):** Separated keyboard and pointer ownership cleanly so typing on the host PC no longer steals or blocks guest keyboard input during couch co-op sessions.
- **RTX HDR staying on despite explicit Off overrides (#236):** Client `rlRtxHdr` and `rlRtxVideo` launch parameters no longer override an explicit per-device or per-app **Off** set on the host, per-app RTX HDR in the web console is now a three-state setting (host / on / off), and virtual display reuse checks now account for the effective Windows HDR mode when switching between RTX HDR and native HDR.
- **Audio stalls, silent reconnects, and startup `audio_loss` warnings (#226):** Skipped redundant Windows audio format writes and default-endpoint switches when the virtual speaker already matches 48 kHz and the target channel count, deferred format restore when playback restore fails, and started WASAPI keepalive before loopback capture with a 100 ms priming window.
- **Launcher port check, USB/IP driver doctor, and cover search (#241, #233, #238):** Fixed `Start Rubylight.exe` falsely reporting a port conflict on non-default ports by including the port in the HTTP `Host` header, recognized healthy `ROOT\USBIP_WIN2\UDE` virtual bus devices in USB/IP driver doctor, and stripped `™`/`®` trademark marks when searching for game covers. Thanks to **Jonathan Norén** (@johonathan, #238).

<details>
<summary>Under the hood</summary>

- **Network and transport tuning:** Cached scratch `WSABUF` arrays and control/address headers across batched UDP `Segments` sends, reused `DatagramPass` backoff timers on video and audio sinks, suppressed Windows `SIO_UDP_CONNRESET` errors and cached `last_peer` in WebRTC media sends, waited with `INFINITE` when the high-resolution waitable pacing timer is armed, cached the active mic AEAD session ID, combined PyroWave send performance-stats locks, and short-circuited `host.peers()` scans during control `idle_park`.
- **Input and cursor:** `butterpollo-win-io` separates `WindowMode::{Visible, NoConsole, Hidden}`, tracks keyboard-driven `SPI_GETMOUSEVANISH` state for one-shot zero-drift `VHF_MOUSE.wake_cursor()` wakes on `Op::Absolute`, adds `ClientCursor::needs_frame()` for static-desktop cursor toggles, and splits `Kbm` keyboard vs. pointer release routing for multiclient co-op.
- **Audio and display:** `audio_route` checks `is_usable_virtual_format` before calling `SetDeviceFormat`, gates deferred format restore on `playback_failed`, `audio::Loopback` starts `KeepAlive` before `IAudioClient::Initialize`/`Start`, `butterpollo-stream` tracks explicit host RTX HDR overrides (`marker && !key`) and `requested_display_hdr` in display lease checks, and DualSense USB/IP speaker forwarding drains in-flight ISO OUT transfers on `SET_INTERFACE(alt=0)`, fades out `< 240`-frame tails, and raises waveform queue depth to 10 frames on a sequenced ENet channel.

</details>

**Tested.** Automated checks passed on this release's code: `rustfmt`, host and Nightjar workspace `clippy -D warnings`, full host and interop Rust test suites (`5,806` passed) and doc tests, web console `svelte-check`, unit tests, and production build, `tools` (`231/231`), `rust/release` (`382/382`), and Homebrew cask (`5/5`) Python suites, full Nightjar Rust (`5,010` passed) and Android unit test suites, and `arch_check`, `i18n`, `code_map`, and generated-docs gates.

## New in 7.4.2

Rubylight 7.4.2 adds per-device and per-app HDR and RTX HDR overrides in the web console and fixes USB/IP repair on incomplete installs, audio restoration after exclusive virtual display streams, false resolution warnings after preparation commands, longer Launch Curtain game startup settles, and native pen eraser hover signaling.

#### What's new

- **Per-device and per-app HDR and RTX HDR overrides (#230):** The web console's device and app override views now include the HDR and RTX HDR settings group (peak brightness, RTX HDR, contrast, saturation, middle gray, and SDR brightness) so you can tailor HDR per client or per game.

#### Fixes

- **USB/IP driver repair on incomplete installs (#233):** Clicking repair in USB/IP driver doctor now passes `-Repair` to the bundled installer instead of failing when an earlier install was left incomplete.
- **Audio default restore after exclusive virtual display streams (#217):** Rubylight now snapshots your default playback and recording devices before switching to an exclusive virtual display, so HDMI and DisplayPort audio endpoints that disappear during display setup are still restored when the stream ends.
- **False resolution warnings after preparation commands (#229):** When a global or app preparation command resizes a physical or RDP display during launch, Rubylight re-checks the display mode afterward so the stream picks up the new size without keeping a stale resolution warning.
- **Longer Launch Curtain settle window (nightjar#258):** The Launch Curtain now waits up to 18 seconds for games that open an intermediate splash screen or shader-compilation window before entering fullscreen.
- **Native pen eraser hover flags (nightjar#283):** Synthetic pen injection now sets `PEN_FLAG_INVERTED` while hovering with an eraser tip and adds `PEN_FLAG_ERASER` on contact.
- **Steam Controller trackpad lift transition (nightjar#237):** Updated `rubylight-vgamepad-proto` so releasing a touch promotes the pending latest continuous sample ahead of the lift transition, preserving quick flick stop positions on the next driver build.

**Tested.** Automated checks passed on this release's code: `cargo fmt`, host and Nightjar workspace `clippy -D warnings`, host Rust test suites (`butterpollo-win-io`, `butterpollo-session`, `butterpollo-stream`, `rubylight-vgamepad-proto`), web console `OverrideCascade` tests, `test_usbip.ps1` (`9/9`), tools and release Python suites, full Nightjar desktop/protocol/Android unit test suites, and Windows/Android/macOS CI builds.

## New in 7.4.1

Rubylight 7.4.1 fixes PyroWave multi-gigabit GF(2^16) FEC overhead, stops Desktop sessions from closing unrelated Windows apps, and lets you disable RTSS frame limiting completely even on high-refresh virtual displays.

#### Fixes

- **Frame limiter Off mode (`frame_limiter_enable`):** **Frame limiter** is now a 3-way setting (**Automatic (virtual displays)**, **Always (physical and virtual)**, and **Off (never use RTSS)**). Existing configs with `frame_limiter_enable = false` now disable RTSS completely while keeping your chosen virtual display refresh rate (2× / 480 Hz / 1000 Hz / VRR); unset configs stay on **Automatic** and `true` stays on **Always**.
- **PyroWave GF(2^16) whole-frame parity overhead:** GF(2^16) PyroWave streams now reserve and send a lean whole-frame parity baseline (2–5%, scaling up only on idle detail headroom) instead of applying the full 20–40% critical-band percentage across the entire frame, paired with Nightjar 7.4.1 keeping high-refresh streams on fast GF(2^8) record framing whenever frames fit.
- **Desktop Close Game closing unrelated Windows applications (#227):** Desktop sessions no longer adopt foreground windows as externally launched games (including when a blank or utility detached entry is configured), and common browsers and terminals (Windows Terminal, Chrome, Edge, Firefox, VS Code, and others) are excluded from store-game tracking.

**Tested.** Automated checks passed on this release's code: host `butterpollo-media-policy` (`pyrowave`, `fec_gf16`) and `butterpollo-stream` (`pyrowave_send`, `desktop_never_tracks_foreign_apps`) test suites, host workspace `clippy -D warnings`, Nightjar protocol/desktop tests (`3,835+` passed) and `clippy -D warnings`, and Android unit tests (`GameLifecycleTest`, `SettingsKeysTest`, `UnusedSettingTagsTest`, `HdrCalibrationTest`).

## New in 7.4.0

Rubylight 7.4.0 brings built-in virtual keyboard, mouse, and Precision Touchpad input, automatic image and file clipboard sync, stronger transport encryption and recovery, RTX Video processing scale with live toggling, calibrated client HDR profiles, a physical monitor privacy curtain, interactive display arrangement in the web console, and lower idle CPU, RAM, and VRAM usage.

#### What's new

- **Built-in virtual input, live image and file clipboard sync, and Guide hotkey:** Rubylight's bundled virtual input driver now provides hardware-origin keyboard, mouse, and Windows Precision Touchpad devices without requiring `usbip-win2` (falling back automatically if unavailable or disabled). Copying images (including screenshots and combined text+image copies) or files with `Ctrl+C`/`Ctrl+V` now syncs automatically both ways when permitted by device settings, and **Keyboard shortcut for Guide button** under **Settings → Input → Controllers** lets keyboard and HTPC players open Steam Overlay or Big Picture without a controller.
- **Stronger pairing, mobile encryption, Hi-Res audio, and recovery:** Rubylight 7.4+ adds certificate-bound password-authenticated pairing (with five-attempt lockout), ChaCha20-Poly1305 encryption for devices without hardware AES, authenticated audio and microphone streams, larger video error-correction blocks, acknowledged long-term reference frame repairs without forcing full keyframes, Hi-Res 24-bit PCM audio up to 176.4 kHz with loss-gated packet repeats, sharper PyroWave detail allocation, live capture-to-display latency telemetry, OS-aware shortcut hints, and client-controlled Dolby audio quality. Stock Moonlight clients stay on the existing protocol unchanged.
- **RTX Video processing scale, live toggling, and calibrated client HDR profiles:** RTX Video enhancement now offers a configurable 50–100% processing scale (globally or per app and device) for SDR and HDR streams and applies toggle, strength, and scale changes mid-stream without restarting the encoder when the capture format stays the same. Per-display black floor, peak brightness, and full-frame luminance calibrated in Nightjar now apply directly to virtual display HDR output and tone mapping from the first frame.
- **Physical monitor privacy curtain and stream-scoped Steam Big Picture:** An opt-in privacy curtain under **Settings → This PC → Privacy** (overridable per device, per game, or live) covers physical monitors with a black screen or custom local image hidden from stream capture, with instant local dismissal via `Ctrl+Alt+Esc` or your display restore hotkey. Stream-scoped Steam Big Picture under **Settings → Games → App behavior** opens Big Picture for Steam games and exits it cleanly when the game closes.
- **Web console display arrangement, stylized covers, USB/IP doctor, pairing prompt, and tray bitrate:** Drag or arrow-key physical and virtual displays directly in the web console (with magnetic edge snapping and saved per-device virtual layouts), get deterministic vector covers for apps without custom artwork, inspect and repair `usbip-win2` driver issues in one click under **Troubleshoot → USB and controllers**, opt into a couch-readable full-screen local pairing PIN prompt under **Network → Pairing**, and adjust live stream bitrate from the Windows system tray.
- **Lower idle CPU, RAM, and VRAM usage:** Idle network, audio, invite, artwork, and settings workers sleep until activity arrives; hardware sensor polling stops when no client or console tab requests telemetry; and streaming FEC/PyroWave pools, capture caches, and static HDR desktops use less memory and drain promptly on disconnect.

#### Fixes

- **Missing HDR10 static metadata on D3D12 NVENC (nightjar#7):** PQ HDR keyframes now always include SMPTE ST 2086 mastering display metadata (and Content Light Level when non-zero) even when D3D12 NVENC omits it, preventing HDR decoder restarts on receivers such as NVIDIA Shield TV.
- **Games losing audio after a brief disconnect and reconnect (nightjar#7):** Virtual speakers now stay active by default while a paused game is still running, avoiding Windows default audio device switches mid-session while still restoring your original speakers when the game closes or the session ends.
- **Wired 1 MiB receive buffer throttling (#144):** Clients advertising a 1024 KiB UDP receive buffer (such as wired Shield TV Pro) now keep full wired burst pacing instead of being capped near 393 Mbps, while smaller Android TV buffers keep burst shaping.
- **Stale web console after host upgrades (#144):** Web console HTML pages now disable stale browser caching so open tabs pick up upgraded builds without a hard refresh.
- **Xbox Moonlight on-screen function keys:** Zero-duration taps (such as F1–F12 and modifier shortcuts from Xbox Moonlight) now hold briefly before releasing so games and overlays register them reliably on both virtual HID and Windows injection paths, and generic modifier releases clear latched monitor-switch state cleanly.

<details>
<summary>Under the hood</summary>

- **Protocol, FEC, crypto, and PyroWave:** Capability-gated `GF(2^16)` Reed-Solomon video FEC blocks up to 8,192 data shards; certificate-bound SPAKE2 (`/access/v1/pake/*`) with per-peer pending-PIN caps and 5-attempt lockout; ChaCha20-Poly1305 control/video AEAD and replay-protected audio/microphone AEAD; acknowledged LTR repair control messages (`0x0350`) with sliced AMF `ltr_marked` propagation; Hi-Res PCM 48 kHz DSP bypass and side-tap; PyroWave incremental distortion rate allocation (`0006` patch) with wire-budget-bounded critical-block parity; and per-frame capture timestamp plus clock-sync telemetry replies.
- **Virtual input, clipboard, and privacy:** `rubylight-vgamepad` UMDF2 driver adds VHF keyboard, relative/absolute mouse, and Precision Touchpad collections with `ERROR_DEVICE_REMOVED` recovery and per-key VHF/`SendInput` route tracking; clipboard staging uses randomized per-session directories, reparse-point checks, bounded blob/file reads, and SYSTEM interactive-user `TEMP` resolution; `PrivacyCurtain` avoids lock-order inversions and drops `WDA_EXCLUDEFROMCAPTURE` windows outside the lock; `pairing_popup` opens in the active console session/input desktop for LAN peers only.
- **GPU and idle efficiency:** RTX Video and `truehdr-runtime` drain D3D11 event queries before NGX `ReleaseFeature`/`Shutdown1`, evict `GpuPool::shared_rtv` on signal reset, and clear 1:1 SDR proxy state; NVENC < 13.0 snapshots static HDR metadata per pending frame; idle workers park on demand; cursor-only static HDR frames skip luminance histogram passes; and `displays.rs` journals positions under the launch transition lock.

</details>

**Tested.** Automated checks passed on this release's code: `cargo fmt`, host and client workspace `clippy -D warnings`, host, interop, and Windows service (`61/61`) test suites, web console type-checking, unit tests, and production builds, tools (`62/62`) and release (`94/94`) Python suites, WDK 10.0.26100.0 builds with InfVerif and Inf2Cat for both `rubylight-vdisplay` and `rubylight-vgamepad`, MSVC `truehdr-runtime` build and tests (`6/6`) against RTX Video SDK 1.1.0, NVIDIA SDK header and fake-driver/unit checks, and hardware `e2e.py` (H.264, HEVC, AV1, VRR, keyframe recovery, behind-window, 1080p60 record, and PyroWave SDR/HDR 4:4:4 with zero AMD encoder hangs), `protocol.py` (`4/4`), and `test_usbip.ps1` runs.

## New in 7.3.2

Rubylight 7.3.2 fixes missing mouse cursors on virtual display streams and VRR stutters while moving a mouse or Steam Controller trackpad, while adding per-device Windows registry settings, configurable game-exit grace, multi-client display sharing, and stronger ROM cover art and scanning.

#### What's new

- **Per-device Windows registry settings (#223):** **Game settings per device** now supports `HKCU\Software\<Company>\<Game>` registry keys (commonly used by Unity games) alongside settings files, with atomic per-device snapshots, crash recovery, and Clear controls in the web console.
- **Configurable game-exit grace delay (#225):** Added **Game exit grace** (`game_exit_grace_secs`, 0–60 s, default 5 s) under App behavior so streams close faster after a game exits on its own, separate from the manual-quit shutdown timeout (`exit_timeout`).

#### Fixes

- **Missing mouse cursor on Direct Driver Push, controller mouse mode, and after touch input (#222, #216, nightjar#262, nightjar#278):** Virtual display capture now keeps hardware cursor separation active for the full session and composites the cursor on the GPU whenever a client expects it in the video, avoiding Windows IddCx mid-stream disarm failures. Also fixed Windows 11 touch-suppressed cursor waking and automatic mouse cursor-state reporting.
- **Stutters on VRR streams when moving the mouse or Steam Controller trackpad (#195):** Stopped encoding and sending duplicate video frames when only a client-drawn cursor moves over a static desktop, while still sending out-of-band cursor updates right away.
- **Multi-client display sharing (nightjar#292):** Clicking **Stream here too** on a second device now mirrors the active game or Desktop virtual display instead of opening an empty second display.
- **ROM folder scanning and automatic cover art (#212):** Fixed ROM title matching for SteamGridDB (years, trailing articles, multi-disc tags, console serial IDs, and dot-separated names), added portrait grid fallbacks, triggered cover fetches right after ROM sync/import, checked per-game subfolder `cover.*`/`folder.*` files, followed symlinked ROM files, and added >260-character Windows path support with clearer skip warnings.

<details>
<summary>Under the hood</summary>

- `idd_push::Session::new` attaches `CursorChannel` before ring delivery (with a bounded 50 ms initial arm wait) and drops mid-stream `set_hardware_cursor(false)` disarming; `rubylight-vdisplay`'s `disarm_ddi` preserves armed state when `IddCxMonitorSetupHardwareCursor` returns a non-success status.
- Replaced the no-op `HidMouse::motion(0, 0)` wake with a non-coalesced `(+1, 0)` / `(-1, 0)` `HidMouse::wake_cursor` pair, passed `size_of::<MOUSEKEYS>()` to `SystemParametersInfoW` in `timing.rs`, and stopped classifying `CURSOR_SUPPRESSED` as an OS-composited cursor in `os_cursor_showing`.
- `encode_frame` skips cursor-only static captures when `leave_pointer_out` is active and no static repeat or cadence tick is due, while draining pending async encoder outputs on `EncodeStep::Skipped`.
- Registry swaps impersonate the signed-in user via `RegOpenCurrentUser`, restrict paths to `HKCU\Software\<Company>\<Game>` (stripping `WOW6432Node` before blocking sensitive Windows prefixes), update existing keys in place to avoid `ERROR_KEY_DELETED`, truncate embedded NULs in `REG_SZ`/`REG_EXPAND_SZ`, round-trip uncommon types via raw hex fallback, and cap values/subkeys/depth/bytes.
- `nvhttp::launch` marks `RESUMES_GAME` for `Role::Stream` joins of the same running app even when `guest_join = off`, and `display_session_machine` permits Desktop display sharing on explicit joins.

</details>

## New in 7.3.1

Rubylight 7.3.1 fixes global RTSS sync mode selection on virtual displays and defensively clears stale hardware-cursor state when attaching to reused virtual displays.

#### Fixes

- **Explicit RTSS sync mode precedence (#144, nightjar#275):** **RTSS sync mode** now defaults to **Automatic** (NVIDIA Reflex on NVIDIA virtual displays and frame-generation games, Front edge sync on other GPUs, Asynchronous on physical displays), and picking any explicit mode globally or in a device/game override now takes precedence instead of being replaced by Reflex.
- **Reused virtual display cursor state (nightjar#262):** Attaching `idd-push` capture to a persistent virtual display now clears any leftover hardware-cursor separation state so Trackpad streams always keep the OS cursor visible.
- **Unreliable control delivery on jittery links:** Pinned the host ENet control peer's packet throttle at full scale (matching Nightjar's client driver) so Wi-Fi/VPN RTT jitter no longer silently drops host-to-client cursor states, Frame Warp tags, or haptics before transmission.

<details>
<summary>Under the hood</summary>

- Removed the unused `runtime_sync` parameter from `framegen::Policy::resolve` and aligned `rtssReflexCaution` and configuration docs with the new `auto` default.
- `idd_push::Session::new` sends a defensive `clear_hardware_cursor(session_id, 0)` on attach (a no-op in the driver when already disarmed).
- `stream::control::event_loop::handle_connect` configures ENet `set_throttle(..., deceleration = 0)` on newly accepted control peers so acknowledgements delayed by link jitter cannot shrink the reliable window or discard `AlwaysUnreliable` packets.

</details>

## New in 7.3.0

Rubylight 7.3.0 adds automatic mouse mode for Nightjar, emulator ROM folder scanning, and 8 Gbps PyroWave support, alongside fixes for unplugged-audio CPU spin loops, virtual display Trackpad cursors, 10-bit SDR brightness, AV1 Dolby Vision bitstreams, and Windows 10 installer GPU detection.

#### What's new

- **Automatic mouse mode for Nightjar (#205):** The host now reports its cursor state to clients that request it so Nightjar switches between captured input and a zero-delay local desktop pointer on its own, confining the pointer to a game window when the game does. Stock Moonlight and older Nightjar clients see no change, and virtual display cursors that cannot be separated from the frame are reported as in-video rather than hidden. Thanks to **Jason Tsorlinis** (@jtsorlinis, #205).
- **ROM folder profiles for emulated games (#212):** Configure emulator profiles under **Games › Where your games come from › ROM folders** (or **All settings › Games › ROM folders**) with an executable, CLI arguments template containing `{rom}`, ROM directory, file extensions, and optional subfolder scanning. Matching ROMs join your library alongside Steam, Epic, Playnite, and manual apps, strip common region/version tags for display titles and SteamGridDB cover art, and launch directly without shell interpretation.
- **PyroWave up to 8 Gbps and smoother bursts for small receive buffers (nightjar#259, nightjar#268):** Raised the PyroWave bitrate ceiling from 2 Gbps to 8 Gbps for high-refresh 10 GbE links (keeping H.264, HEVC, and AV1 at their 2 Gbps hardware limit), and added client UDP receive-buffer pacing so devices whose OS grants under 2 MiB receive smaller, steadier bursts without changing large-buffer clients.
- **Launch Curtain fullscreen settle grace (nightjar#258):** When a game's first foreground window is a small splash screen or launcher (`< 85%` of the streamed monitor area), the Launch Curtain now holds for up to 7 seconds so the game can expand into fullscreen or borderless-fullscreen before lifting, while still honoring prompts, manual dismiss, and the 45-second timeout.
- **Host environment diagnostics in Native API (nightjar#269):** `/api/native/v1/capabilities` now exposes optional host `os`, `gpu`, `gpu_driver`, and `git_commit` details for Nightjar's Control Center diagnostics and problem reports without affecting older or third-party clients.

#### Fixes

- **Audio restore CPU spin and log flood when a previous output is unplugged (#217):** Stopped a self-triggering 25 ms retry loop when a stream ended while the prior default audio device (such as an unplugged USB headset or powered-off HDMI TV) was unavailable, keeping `butterpollo.log` clean while waiting for the device to return.
- **Missing mouse cursor in Trackpad mode on virtual displays (nightjar#262, nightjar#278):** Virtual displays no longer arm hardware cursor separation before a client enables local cursor or Frame Warp, and disarming now uses valid IddCx bounds so DWM keeps compositing the OS cursor in Trackpad mode.
- **Dim or shifted 10-bit SDR streams on Windows 11 ACM / FP16 desktops (#221):** Stopped dividing non-HDR FP16 captures by Windows' HDR SDR-content brightness slider (or the 100-nit fallback) and set AMD AMF's AV1 output matrix coefficient explicitly so AV1 10-bit SDR streams keep full brightness and exact color signaling.
- **AV1 Dolby Vision metadata compatibility (nightjar#249):** Stopped inserting a redundant HDR10+ metadata unit ahead of the Dolby Vision RPU on AV1 Dolby Vision streams (AMD AMF and NVIDIA NVENC) while preserving Dolby Vision and standalone HDR10+ metadata.
- **Windows 10 installer GPU detection (#220):** Setup now enumerates GPUs via DXGI first (skipping software and Microsoft Basic Render adapters), falls back to SetupAPI display hardware IDs and registry keys, and logs every adapter and failure to `butterpollo-setup.log` so cards such as the GTX 1660 Ti are detected reliably.

<details>
<summary>Under the hood</summary>

- **Audio restore watcher (`#217`):** Format restore now skips no-op writes and clears the saved format from `audio-recovery.json` once restored even while default-device restore is still pending; `PendingRestoreWatch` ignores `OnPropertyValueChanged` bursts, debounce and `SETTLE_SCHEDULE` backoff measure real elapsed time instead of returning early on a pre-armed thread park token, and unchanged background retry failures log at `debug` level.
- **Virtual display cursor and Windows 11 wake (`nightjar#262`, `nightjar#278`):** `idd-push` skips arming hardware cursor separation until a client opts into local cursor or Frame Warp, disarms with non-zero `1x1` IddCx capability bounds, checks the `CURSOR_SUPPRESSED` bitmask, and populates valid Mouse Keys speed fields when falling back to `SendInput`.
- **Protocol, pacing, and bitstream details (`nightjar#249`, `nightjar#259`, `nightjar#268`, `#221`):** Switched PyroWave bitrate calculations to 64-bit bps; read `x-rl-video[0].recvBufKiB` during RTSP setup to cap packet pacing, segmented batch size, and keyframe bursts below 2 MiB; removed redundant `0x003C` T.35 OBUs ahead of `0x003B` Dolby Vision RPUs on AV1 Dolby Vision streams; and set `Av1OutMatrixCoeff` on AMD AMF AV1 encoders.

</details>

## New in 7.2.0

Rubylight 7.2.0 focuses on stream smoothness, session reliability, and everyday polish: virtual display and WGC frame pacing have been reworked for even frame delivery out of the box, HDMI audio restore, monitor power-off, physical HDR, and Trackpad cursors are fixed, and 70+ low-level settings and legacy paths have been retired in favor of measured defaults.

#### What's new

- **Smoother virtual display and WGC frame pacing (#144, #195):** Reworked virtual display and Windows Graphics Capture timing (turning off virtual display `BurstPacer` waits by default, enabling WGC `FrameArrived` wakeups, and fixing timestamp bias and arrival-pacing holds) so 60, 120, and 144 fps streams hold steady cadence without tweaking settings.
- **Simpler settings and cleaner virtual display path (#215):** Retired 70+ raw AMF, NVENC, and diagnostic micro-knobs that caused regressions, and removed in-driver virtual display encoding (`vdd_in_driver_encode`) so virtual display streams stay on the lower-jitter host capture and encode pipeline and no longer send double frame rates on 60 fps requests.
- **Responsive web console across phone, tablet, and desktop:** Rebuilt narrow-screen layouts for `/`, `/sessions`, `/clips`, and `/settings` with zero horizontal overflow from `360px` to `1440px` across English, German, and CJK languages.

#### Fixes

- **HDMI audio sink restoration (#217):** Teardown now releases virtual displays before restoring Windows audio routes, unlocks the route guard before arming the endpoint watcher, and retries on a graduated 250 ms to 8 s schedule (plus a 30 s safety poll) while preserving overlapping device events so delayed HDMI/TV outputs stop staying stuck on Steam Streaming Speakers.
- **Main PC monitors not turning off, post-disconnect monitor wake, and lost cursors (#216):** Cleared stale `"extended"` overrides when **Exclusive** virtual display layout is configured, ignored recovery and secure-desktop transitions when remembering device layouts, added a post-disconnect stray-monitor watch that switches back off any previously disabled physical displays Windows re-enables after a virtual display unplugs, and disarmed virtual display hardware cursors with zeroed bounds across sleep and display departure.
- **Shared virtual display 1000 Hz VRR launch failures:** Joining an existing shared virtual display with VRR enabled now falls back to the fastest listed refresh rate Windows accepts (or keeps the shared display's existing refresh) instead of failing Desktop launch with HTTP 503 when Windows refuses 1000 Hz.
- **Trackpad mouse cursor visibility (#262):** Gated virtual display hardware cursor separation and WGC cursor capture per consumer so Trackpad mode renders the OS cursor on both `idd-push` and WGC streams while keeping hardware cursor separation for client-cursor and Frame Warp sessions, plus a zero-delta HID / Mouse Keys wake on Windows 11 systems without a physical mouse.
- **Physical-display HDR retention (#145):** Kept the 2 s HDR fallback grace window and FP16 duplication priority during mid-stream WGC-to-Desktop-Duplication failovers once HDR has been seen.
- **Long-session HEVC freezes without LTR and on NVIDIA (#213):** Extended periodic 30,000-frame HEVC keyframe rollover to non-LTR AMD sessions and NVIDIA NVENC (`NV_ENC_PIC_FLAG_FORCEIDR`), preventing 16-bit picture order count wrap freezes after 32,768 frames.
- **RTSS frame caps, PyroWave ceiling, WGC wake, and driver repair:** Raised the RTSS `SaveProfile` IPC timeout and preserved healthy host-owned limiter state across stream resets, normalized the `dda` capture alias, raised the unhinted wired PyroWave pacing ceiling to 800 Mbps, added automatic physical WGC capture reopen after display wake or mode changes, and fixed `LocalSystem` driver self-repair with Code 28 gamepad recovery guidance.
- **Web console labels and locales:** Shortened **Virtual display mode** option labels with narrow-select truncation, standardized device permission wording to `"quit games"`, and cleaned stale `rtss.desc` copy across non-English locales.

<details>
<summary>Under the hood</summary>

- **Measured host & virtual display pacing:** In our measurements on the virtual display, `1440p120` WGC dropped from 79 long intervals and 186 `>±4 ms` arrival intervals (`capture p95` 19.40 ms, `claim p95` 7.27 ms) to 0 long intervals and 0 post-warmup `>±4 ms` intervals (`capture p95` 0.70 ms, `claim p95` 0.04 ms); `1440p144` WGC held 144.001 fps with 0 long intervals and 0 post-warmup `>±4 ms` intervals; a 30-minute `1440p120` soak completed 216,108/216,108 frames at 120.074 fps across 7 `#213` POC rollovers with 0 freezes. On a second PC (`1080p120` window WGC), `host_total` p95 dropped from 15.832 ms to 4.925 ms with `>4 ms` cadence errors dropping from 734 to 1 (0 post-warmup); `1080p60` PyroWave over window WGC cut `send` p95 from 8.416 ms to 1.831 ms and `host_total` p95 from 24.306 ms to 4.577 ms.
- **Simplification and dead-path cleanup:** Removed `vdd_in_driver_encode`, duplicate D3D11 pixel shaders (`hlg_scene_cs`), `wgcc` constant-rate mode, `idd-push` keyed-mutex fallback, `amd_vpe`, dead `AdaptiveFec`, the unreachable no-JS console fallback, and 36 unreferenced probes; unified Windows PnP recovery into `butterpollo-win-pnp`, shared `rubylight-wire` with Nightjar, restored the non-wrapping `ReplayWindow` sequence guard, and retired unused config keys cleanly with migration support.
- **Web console layout details:** Stacked `History` rows into 2-column cards below `640px`, compacted `Clips` columns and badge wrapping, added dynamic overflow fades and a `44×44px` scroll cue on the `/settings` contents track, and constrained `.stage` grid tracks (`minmax(0, 1fr)`) so active-session headers never overflow at `861px–1024px`.

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), WDK virtual display and virtual gamepad driver builds, local host, interop, web, tools, and release suites, and pre-release hardware validation (including a 30-minute 1440p120 soak and real-client Nightjar Desktop, handheld, and Gamescope runs). NVIDIA NVENC paths were checked against SDK 13.0 headers and fake-driver/unit tests.

## New in 7.1.2

Rubylight 7.1.2 fixes multi-gigabit packet pacing on high-bitrate PyroWave streams and stops AMD HEVC streams with long-term reference recovery from freezing on LG webOS TVs after ~9 minutes.

#### Fixes

- **Multi-gigabit packet pacing (#211):** Fixed a 7.0.4 regression that clamped sub-500 µs batch send slack and timer wake lead to half the batch interval, forcing a Windows waitable-timer sleep on every batch and capping PyroWave 4K120 / 2.5GbE+ streams around ~900 Mbps with extra send latency and frame drops.
- **HEVC long-term reference freezes on LG webOS TVs (#213):** AMD HEVC streams with long-term reference recovery now force a fresh keyframe every 30,000 frames so hardware decoders that wrap 16-bit picture order counts do not freeze 32,768 frames after the last keyframe.

<details>
<summary>Under the hood</summary>

- **Pacing & waitable timers (`butterpollo-media-policy`, `butterpollo-win-graphics`):** Removed the half-interval clamps in `Pacer::sent` and `Timer::wait_paced` so sub-lead bursts accumulate until the deadline passes the measured timer wake lead, while still decaying latched timer leads once accumulated waits sleep.
- **HEVC LTR rollover (`butterpollo-media-policy`, `butterpollo-win-graphics`):** Added `References::needs_idr_rollover` at `HEVC_POC_ROLLOVER_FRAMES = 30_000` for `Counter::PictureOrder` and wired it into `amf::Encoder::encode_gpu`.

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), local host, tools, and release suites, and pre-release hardware validation. NVIDIA NVENC paths were not changed in this release.

## New in 7.1.1

Rubylight 7.1.1 fixes the 7.1.0 virtual display HDR frame-rate dip, closes device unpairing, controller-launch, USB detach, and WebRTC/web-console resource leaks, and hardens the in-driver virtual display encoder.

#### Fixes

- **Virtual display 120 fps HDR frame pacing:** Cached the virtual display adapter vendor per session, skipped Win32/DXGI/CCD/WUDFHost probes whenever in-driver encoding is already ineligible (such as dynamic HDR metadata streams), and throttled HDR polling inside the direct loop so 120 fps HDR virtual-display streams no longer dip every 250 ms.
- **Device unpairing, disabling, and invite reuse:** Unpairing or disabling a device (including **Unpair all**) now cancels in-flight launches, removes active and pending guest places, unplugs parked virtual controllers across both screens and roles, notifies WebRTC, and refreshes Internet Play rendezvous entries. Pairing an already-paired owner device via an invite no longer burns the single-use invite.
- **USB forwarding detach and failed-launch controllers:** Stopping a USB device while it is still opening now closes the loopback relay and waits for the in-flight driver attach to report its hub port, marking failed detaches as `detach_failed` for console retry instead of losing track of them. Failed or cancelled launches now unplug freshly prepared `rlControllers` immediately.
- **Browser guest rooms, UPnP port cleanup, and web console sockets:** Returning HTTP 409 with guidance when opening a guest room with a disabled console device (instead of HTTP 500), syncing guest network deadlines before waking UPnP port unmapping when invites are revoked or guests leave, keeping per-guest keyframe backoff intact after connect, and closing WebSockets cleanly on `/stream` and `/play` errors or unmount.

<details>
<summary>Under the hood</summary>

- **In-driver virtual display encoder (`rubylight-vdisplay` + `rubylight-vdisplay-proto`):** Fixed a 100% CPU drain livelock on format changes while frames are in flight, moved `stop_event` to `Arc<OwnedHandle>`, fixed a `retain_surface` GPU slot race, wired `wire_seq` and `InvalidateRefFrames` ranges with `AU_RECOVERY_ANCHOR`, gated `LTR_ACTIVE` and API 12+ `INIT_BUFFER_FORMAT`, populated `frame_cap_bytes` for VDD AMF slice streaming, and added H.264/HEVC VUI color parameters and AV1 transfer characteristics verified against NVENC SDK 13.0 headers.
- **Window enumeration:** Cleared `SetLastError(0)` before `EnumWindows` in `butterpollo-win-io` so `ERROR_SUCCESS` early stops no longer fail enumeration.

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), WDK virtual display driver compilation, local host, web, tools, and release suites, and pre-release hardware validation. NVIDIA NVENC paths were checked against SDK 13.0 headers and unit/fake-driver tests.

## New in 7.1.0

Rubylight 7.1.0 is our biggest speed and polish jump since 7.0: virtual displays now encode straight inside the display driver with zero extra GPU copies, host-side AMD encoding runs faster at high refresh rates, runtime bitrates open all the way up to 2 Gbps, and dozens of long-standing HDR, RTX HDR, RTSS, browser-streaming, and Couch Menu rough edges are gone.

#### What's new

- **Zero-copy in-driver virtual display encoding:** Eligible streams on Rubylight's virtual display now encode straight off the Windows compositor's swap-chain surface inside the virtual display driver on AMD (AMF) and NVIDIA (NVENC) GPUs, cutting out the cross-process texture copy, cross-process GPU fence, and separate color-conversion pass, with multi-slice H.264/HEVC subframe delivery and hardware cursor separation intact. Whenever a host-side feature turns on (Couch Menu, Frame Warp, Encoder Focus, dynamic HDR metadata, scaling, or a guest joining), the stream hands off to the host encoder without dropping and switches right back once it closes. Controlled under **Picture → Streamed display** (`vdd_in_driver_encode`).
- **Faster high-refresh AMD encoding and deeper fallback ring:** The host AMF encoder now extracts compressed bitstreams and releases driver buffers off the session thread, defers synthetic repeat frames while VCN is busy, enables AMF's low-latency internal pipeline flags by default, and widens the virtual display's fallback frame ring from 4 to 6 slots to absorb compositor bursts.
- **Up to 2 Gbps runtime bitrates and sharper PyroWave cadence:** Runtime rate changes (`0x553C`), `/bitrate`, and link-rate adaptation no longer cap H.264, HEVC, and AV1 at 500 Mbps; they now open up to the 2 Gbps protocol ceiling (clamped to each GPU driver's real limit). On 120–240 Hz PyroWave streams, steady 24–60 fps video and games now get up to a 60 Hz frame budget (at most 4× nominal) instead of being starved by high-refresh pacing.
- **Native Steam Deck raw input passthrough:** Paired with Nightjar 7.1.0, Steam Deck gyro, dual trackpads, and L4/L5/R4/R5 back grips route straight to the host without false unmapped-grip warnings.
- **Six more Couch Menu languages:** Spanish, French, Italian, Portuguese, Brazilian Portuguese, and Swedish now render natively in the Couch Menu alongside English and German.

#### Fixes

- **RTX HDR (#208) and physical-display HDR (#145):** Fixed the global **Settings → Picture → HDR → RTX HDR** toggle being ignored, fixed `rtx_hdr_sdr_brightness` not brightening TrueHDR output, kept global RTX HDR tuning intact on the desktop, fixed mid-stream RTX HDR on/off transitions washing out colors or locking HDR off until restart, and fixed physical displays delivering FP16 under Windows 11 Auto Color Management or mid-stream HDR-off Desktop Duplication staying stuck in dim PQ HDR.
- **RTSS frame caps and live FPS switches:** Fixed RTSS leaving a permanent FPS cap on your PC after fractional-rate streams (59.94 / 119.88 fps) or omitted default keys, and retargeted both RTSS and virtual display refresh rates during live FPS/mode switches (`0x5532` / `0x553C`).
- **Wi-Fi bitrate recovery and LAN invites:** Fixed bitrate staying permanently crushed after a brief Wi-Fi loss burst during calm/menu/30 fps scenes or FEC-repaired loss, fixed LAN-only invites and pasted invite messages, prioritized real LAN adapters ahead of WSL/Docker/Hyper-V/VPN interfaces, and moved blocking invite/guest operations off async worker threads.
- **Couch Menu, Launch Curtain, audio, and DVR:** Stopped relative-mouse left-click holds from popping the Couch Menu open mid-fight, fixed mouse aiming and clicking inside the open Couch Menu, cleared 45-second Launch Curtain hangs on UAC prompts, unfocused/minimized launches, and windowed store games (Epic, EA, Ubisoft, Battle.net, Xbox), routed **Play audio on this PC too** to real speakers if Windows was left on Steam Streaming Speakers, fixed `POST /api/reset-display-device-persistence` silently skipping entries owned by the running host, and fixed Stream DVR hanging on static screens or undercounting disk quota across resolution/HDR splits.
- **Web Console, `/play` / `/guest` browser streaming, multi-client, and Setup:** Recovered muted with an unmute prompt instead of killing `/play` and `/stream` on browser autoplay blocks, eliminated double cursors on keystrokes in `/play`, locked `Esc` in fullscreen and released held keys on tab switch in `/stream` and `/guest`, fixed false red Steam sync errors, un-clearable public IP inputs in Guest Invite, GOG trailing-backslash launches, WebRTC ICE restart stalls, Party Audio speaker-mirror startup races, Quick Suspend rollback/owner checks, launch-only device `/resume`, `.webp`/JPEG MIME types, and de-elevated the Setup finish button so it no longer launches your browser as Administrator.

<details>
<summary>Under the hood</summary>

- **In-driver virtual display transport (`rubylight-vdisplay` + `rubylight-vdisplay-proto`):** Added `CAP_IN_DRIVER_ENCODE`, `IOCTL_SET_ENCODE` (`0xB0F`), `IOCTL_ENCODE_CTL` (`0xB10`), and a sealed shared-memory AU ring with generation-scoped `EncodePool` lifetimes, idle surface retention for static-desktop IDRs, host-side immutable heap bounds validation, `MaxAUSize` FEC caps, real `IDXGIOutput6` HDR metadata forwarding, HLG/SDR transfer mapping, and clean host fallback with wire-sequence and slice-delivery handoff.
- **Encoder and capture internals:** Corrected codec-specific AMF bit-depth and AV1 nominal-range property names, raised `amf-output` slow-call warning thresholds above the 50 ms query wait, moved `encoder_focus` extraction disable ahead of `SubmitInput`, removed the global `ACTIVE` audio-route mutex hold during Steam Microphone installation, stripped XML 1.0 illegal control characters in NVHTTP responses, and resolved co-op cover art in `/appasset`.
- **Virtual display scaling clarity (#207):** Updated the visible description of **Virtual display scaling** in Settings to note that client display scaling requests take priority (set Nightjar's **PC Display Scaling** to **PC's own** to use the host setting).

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), WDK virtual display driver compilation, local host, web, tools, and release suites, and pre-release hardware validation. NVIDIA NVENC, D3D12, and RTX HDR paths were checked against vendor headers and unit/fake-driver tests.

## New in 7.0.4

This release lets you open this PC directly to browser guests without starting a local stream first, fixes Svelte 5 confirmation dialogs and shared virtual display scaling, and ships a broad reliability and efficiency pass across Party Audio, DVR, WebRTC, AMF/NVENC, pacing, and the web console.

#### What's new

- **Open this PC directly to browser guests (#189):** Click **Guests → Open this PC** in the web console to share your physical monitor straight to browser guests while you play locally, without starting a browser-tab stream or changing your monitor layout, running apps, or PC speakers. Starting a normal Moonlight or WebRTC stream ends the guest room cleanly.

#### Fixes

- **Web console confirmation dialogs (#204):** Fixed confirmation dialogs in the Svelte 5 web console failing to dismiss when clicking Cancel or Confirm.
- **Secondary streams on a shared virtual display (#188):** Secondary clients joining a shared virtual display can now attach at any requested resolution with per-stream scaling instead of failing with HTTP 503, while preserving the active display's DPI scale, HDR state, and ICC profile.
- **Remote Input disconnects on Moonlight and Voidlink:** Sends a single minimal black keyframe over UDP when a client opens a video channel for Remote Input, preventing stock Moonlight and Voidlink clients from timing out after ~20 seconds with a "session connection is being blocked" error while keeping GPU usage at zero.
- **Remote Monitor placement and Exclusive virtual display layout:** Remote Monitors now keep your PC displays on when Virtual display layout is set to Exclusive, remember where you position them in Windows Display Settings instead of resetting them to the far right, and explicit per-app or global Virtual display layout choices now override stale auto-learned device layouts.
- **Party Audio glitches and teardown locks:** Moved Windows audio endpoint probing and host-output mode changes off the live audio callback onto a dedicated worker, keeping speaker toggles and session teardown smooth and race-free.
- **DVR clip integrity and recording smoothness:** Switched DVR recording writes to an asynchronous writer with streaming fMP4 muxing and synchronized in-band frame-drop recovery so slow disks cannot stall video delivery or corrupt recorded clips.
- **Multi-client, Quick Suspend, and WebRTC reliability:** Fixed multi-client teardown and Continue Here ownership edge cases, hardened Quick Suspend auth and hotkey launch cancellation, parked GPU/Opus work cleanly while browser guest rooms have zero viewers, and completed end-to-end WebRTC ICE restarts.
- **AMD AMF and NVIDIA NVENC stability:** Fixed AMF skipped-frame retirement, ROI surface reuse, HDR stats and planar dimension validation, and NVENC D3D12 fallback latching.
- **Lower idle CPU and console overhead:** Reduced background polling, log-redaction, and library-scan overhead, moved blocking host work off async runtime threads, and deduplicated web console polling while keeping live `/api/metadata` fields up to date during streams.

<details>
<summary>Under the hood</summary>

- **Pacing and input responsiveness:** Capped frame-pacing lead drift, tracked actual sent packet counts in the send ledger, gated control-thread input paths atomically with coalesced virtual mouse updates, and widened couch-mirror ring headroom.
- **Display and GPU hot paths:** Made DPI baseline restore abortable on reconnect, guarded hotplug settle skipping against active display leases, added an LRU cache for `Compute::open` handles, inlined D3D12 cursor uploads, and pooled AMF ROI surfaces.
- **Session and transport hardening:** Drained in-flight encoder outputs before 0-viewer guest-room parking, kept `VirtualHid` readiness synchronized across plug transitions, and closed `party_audio` teardown races.

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), local host, interop, tools, and release suites, targeted GPU suites, and pre-release hardware validation. NVIDIA NVENC/D3D12 paths were checked against vendor headers and unit/fake-driver tests.

## New in 7.0.3

This maintenance release fixes NVIDIA NVENC HEVC 10-bit 4:4:4 CUDA registration, automatic audio restore when HDMI TVs/receivers are powered off at stream end, mapped network drive app launches, MoonDeck `--no-quit-after` game exits, guest join notifications and monitor handling for console-launched games, idle desktop GPU usage, and Steam Deck controller passthrough over `usbip-win2`.

#### Fixes

- **NVIDIA NVENC HEVC 10-bit 4:4:4 CUDA registration (#202, #203):** Register D3D11 textures with `CU_GRAPHICS_REGISTER_FLAGS_NONE` instead of `READ_ONLY` so 10-bit 4:4:4 NVENC streams start cleanly instead of failing with `cuGraphicsD3D11RegisterResource failed (1)`. Thanks to **morka842** (@morka842, #203).
- **Automatic audio default restore when HDMI TVs or receivers return (#200):** Verify Windows audio and microphone defaults after stream teardown so silent no-op switches on powered-off HDMI endpoints stay pending, and watch Windows endpoint events to restore your previous speaker or microphone automatically as soon as it comes back online (while clearing the pending restore if you manually switch to another device).
- **Apps on mapped network drives (#198):** Impersonate the signed-in user's token when checking or creating working directories and launching user apps from the Windows service, fixing `The directory name is invalid (0x8007010B)` failures and missing inferred working directories on mapped network drives.
- **External games left running on launcher exit (#197):** When a launcher command (such as MoonDeck with `--no-quit-after`) exits on its own, Rubylight now leaves externally launched games running instead of closing them, while explicit Quit and terminate-on-pause stops still close them.
- **Guest join alerts and host display handling for console-launched games (nightjar#246):** Waiting guest join requests now raise a Windows tray notification and a global approval banner across every Console page (not only Home), display `Playing on this PC` for console-launched games, and stream the host's physical monitor as-is instead of creating a virtual display that blanks the host monitor.
- **Lower idle desktop GPU usage (#180):** When `minimum_fps_target` is left at its default, a completely still desktop now backs off from 20 fps to 2 fps keepalives after 2 seconds (resuming at full rate with zero added latency on the next real frame), and NVENC now reuses its cached converted frame on cursor-only desktop updates instead of re-running 4K conversion and HDR metadata passes during idle pointer movement.
- **Steam Deck controller passthrough over `usbip-win2`:** Setting **Steam Deck controller** to **Steam Deck** now attaches the virtual Steam Deck pad even when a client announces an Xbox controller (paired with Nightjar 7.0.6 announcing the Steam Deck as a Steam controller for **Auto** mode).

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), local host, interop, tools, and release suites, Nightjar Android/Desktop test suites, and pre-release hardware validation. NVIDIA NVENC/CUDA paths were checked against the vendor's headers and fake-driver tests.

## New in 7.0.2

This maintenance release fixes NVIDIA D3D12 H.264 initialization, mid-session capture recovery crashes, orphaned per-device game settings after a host crash, inverted device-drawn cursors, 20:9 virtual display refresh rates, and slow stream startup on PCs with disabled Steam Streaming Speakers.

#### Fixes

- **NVIDIA D3D12 H.264 encoding (#190):** H.264 sessions now open on the D3D12 compute-queue encoder instead of failing with `Encode Width / Height is greater than MaxWidth / MaxHeight` and falling back to D3D11.
- **Mid-session capture recovery & multi-client crash (#186):** A lost capture (and its WGC helper) now stays alive until every active stream releases its frames, including on failed recovery, instead of freeing itself under live sessions.
- **Orphaned games with per-device settings (#187):** After a host crash leaves a game running with swapped settings files, restarting the host now adopts that running game so clients can list and quit it and restore its files cleanly when it exits.
- **Device-drawn inverted cursors (#192):** Windows inverted cursors now keep their white outline around the black glyph instead of drawing as a solid black silhouette, and clients requesting larger cursors can receive shapes up to 127 px whole.
- **20:9 virtual display refresh rates (nightjar#197):** Phones with 20:9 panels (such as 2400×1080 at 120 fps) now receive their native resolution at the stream's refresh rate instead of falling back to 16:9 or 60 Hz.
- **Headless extended-layout warning (#193):** Extended-layout streams on hosts without a physical monitor no longer log false `"Windows did not apply the extended display layout"` warnings.
- **Faster startup with disabled Steam Streaming Speakers (#144):** The host no longer reinstalls Steam Streaming Speakers and waits up to 5 seconds on every launch and reconnect; it warms the driver once at startup, restores any moved Windows audio default, and never repeats a futile install while the endpoint stays absent.

<details>
<summary>Under the hood</summary>

- **Launch preparation timing:** Host logs now time each preparation stage separately (app configuration, audio route, app environment, game settings and files, each preparation command, and app start) so slow launches identify the exact step.
- **Virtual display mode list & EDID:** The client's requested resolution is offered at the faster of the host's applied mode and the stream's rate, non-standard configured rates below the advertised rate are explicitly offered, and the EDID's preferred timing follows it.
- **Cursor protocol v2 (`0x5541`):** Added `cursor_shape_large` capability negotiation so v2 clients receive shapes up to 127 px (and original extents for shrunk cursors) while v1 hosts and WebRTC stay at 96 px.
- **Orphan adoption safety:** Process adoption verifies PID creation times before taking ownership and serializes with console "Put back now" and stop paths.

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), local host, interop, tools, and release suites, Nightjar Android/Desktop test suites, and pre-release hardware validation. NVIDIA NVENC, NVAPI, and D3D12 H.264 paths were checked against the vendor's headers and fake-driver tests.

## New in 7.0.1

Zero-latency client-side cursors arrive across Nightjar and browsers, Frame Warp 2 moves to full 3D rotational projection with crosshair lock, and high-refresh pacing, VRR idle load, and per-game PC speaker routing all get sharper.

#### What's new

- **Zero-latency client-side cursor across Nightjar and browsers.** Your mouse pointer now draws locally at your screen's native refresh rate in Nightjar Desktop (including Captured mouse mode), Nightjar Android, and WebRTC browsers (`/play`, Stream, and Guest) instead of waiting on a video round trip. When RTX HDR or RTX Video runs on a virtual display, the cursor separates before enhancement so it stays sharp and bright instead of being blurred or dimmed.
- **Frame Warp 2 upgraded to 3D rotational projection & crosshair lock.** Camera turns now project through a full 3D perspective turn instead of a flat 2D shift, with joint stick+gyro learning when you aim with both together, central reticle protection so your crosshair stays pinned at center, and HDR-safe border fades.
- **Per-game and per-device "Play audio on this PC too" (nightjar#215).** Keep audio playing on your PC's speakers or AV receiver per game (under Sound & couch menu), per device, or globally without being overridden by virtual speakers.
- **Phase lock toggle (`phase_lock`, #176).** Turn host Phase Lock on or off under **Picture → Frame pacing**, or override it per device and per game.

#### Fixes

- **High-refresh Phase Lock & FPS caps (#176):** Stopped Phase Lock from running streams ~1% too fast on 90 Hz+ panels (which caused periodic frame drops), and stopped it from pulling 1-fps-below-refresh caps (like 59 on 60 Hz, 89 on 90 Hz, or 239 on 240 Hz) back up to panel refresh while keeping broadcast fractional rates locked.
- **Lower idle virtual-display GPU load on VRR streams (#180):** Sustained desktop motion on 480/1000 Hz virtual displays now caps cleanly to 2x stream FPS instead of spinning at 230–480 fps while active games remain unpaced.
- **Browser mouse release:** Pressing `Ctrl+Alt+Shift+Z` or clicking outside the stream picture in WebRTC **Stream**, **Guest**, and `/play` pages now keeps the mouse released instead of snapping back on hover.
- **Safe upgrades from 7.0.0:** Trimmed redundant host settings while keeping existing NVENC minimum-QP values and library auto-sync choices intact on upgrade.

<details>
<summary>Under the hood</summary>

- **Cursor pipeline (`0x5542` & WebRTC):** Added live host cursor position sync (`0x5542`) alongside `0x5540`/`0x5541` with letterbox-accurate hotspot mapping, monotonic sequence tracking across reconnects/toggles, Encoder Focus ROI centered on the cursor hotspot, static-desktop repeat-cache reuse (skipping redundant RTX neural passes on cursor-only moves), a 1 MiB WebRTC SCTP send buffer, a bounded 32-entry LRU cursor image cache, and reliable initial cursor sync for late-joining guests.
- **Frame Warp 2 internals:** Added exact 3x3 rotational homography, scanout-lead prediction, joint stick+gyro RLS with locked-lag hysteresis, per-axis pitch-clamp gating and decay, and pinned-cursor gating so hidden game cursors do not trip the menu check.
- **Input & congestion tuning:** Cut virtual gamepad IOCTL heap allocations, worker lock contention, and control-channel ACK delay. Added startup standing-queue detection (tuned to ignore flat EWMA route-change RTT jumps), learned lower probe ceilings, IDR storm rate-limiting, and log-storm coalescing.
- **Audio routing:** `play_audio_on_pc` now ignores global `virtual_sink` when enabled and re-acquires the audio route when resuming an app from a device with a different preference.

</details>

**Tested.** Automated checks passed on this release's code: Rubylight's Windows CI (`rust/build.ps1`: formatting, clippy, host, service, and web console test suites, release build, and Certum signing), local host, interop, tools, and release suites, Svelte `svelte-check` and 669 web console tests, and Nightjar Android/Desktop test suites. NVIDIA NVENC, NVAPI, and RTX HDR/Video hardware-cursor paths were checked against the vendor's headers and fake-driver tests.

## New in 7.0.0

- **Cleaner physical-display HDR across exclusive-fullscreen transitions.** Desktop Duplication now refreshes live display colour state before choosing HDR capture formats, accepts 10-bit PQ (`R10G10B10A2_UNORM`) alongside FP16 when active, ignores uninitialized initial empty frames, and automatically returns to Windows Graphics Capture once an exclusive-fullscreen application leaves the display.
- **Smoother desktop and browser arrival pacing.** Windows Graphics Capture recovers smooth scanout intervals from future DWM timestamps, Desktop Duplication pointer-only updates no longer fragment active picture cadence or trigger spurious phase locks, 1:1 display streams keep phase lock standing aside through brief compositor jitter, and arrival prediction caps waits short of `late` send gaps when a 240 Hz display skips occasional refreshes.
- **Host-synced Nightjar library and profiles.** Paired Nightjar devices can now sync per-game launch profiles, library metadata, and cached box art directly through the host with per-device isolation and safe concurrent updates.
- **Bounded NVIDIA D3D12 submission depth and safer fallback.** Native D3D12 NVENC sessions now cap queued frames in flight to one in the Lowest latency preset and two by default, reuse pre-registered conversion and bitstream ring buffers across frames, and drain safely before switching to the D3D11 graphics queue if a D3D12 fence times out or the device is lost.
- **Tighter NVIDIA rate control and recovery.** When the frame budget guard hits P1 over budget, two-pass encoding now steps down to single-pass to keep frame times predictable; in-place dynamic bitrate updates preserve single-frame VBV and low-latency settings without draining the pipeline; temporal AQ is strictly gated on zero lookahead and zero B-frames; and reference-frame invalidation tracks retained DPB slots so loss recovery avoids unnecessary full keyframe resets.
- **Smoother RTX HDR and RTX Video transitions.** Toggling pre-encode filters that keep the same resolution, pixel format, and shared texture path now swaps textures over GPU fences without tearing down the converter or encoder session, while format changes such as SDR to FP16 RTX HDR drain and rebuild cleanly.
- **AMD AMF queue-drain diagnostics.** High-refresh AMD AMF streams now record queue-drain waits, input-surface ownership waits, and full-queue retries in stall snapshots, slow-drain warnings, and session release logs to help diagnose backpressure at high frame rates.
- **Smoother high-frame-rate WebRTC pacing.** Browser play's video send queue now scales its UDP pacing batch ceiling to the stream's frame period so high-refresh streams spread packets evenly across each frame.
- **More resilient browser play (WebRTC).** Browser sessions now negotiate transport-wide congestion feedback (`transport-cc`) to adapt video bitrate smoothly under loss, NACKs, or pacer backlog, extend the brief-network-handover grace window to 12 seconds while accepting client trickle ICE candidates, and shield the host encoder from slow `/guest` viewers with tighter 2-frame per-guest send queues.
- **Couch Party Audio routing and spatial mix.** Every streaming device can now balance game volume, party voice volume, optional voice ducking (Off, Subtle -6 dB, Clear -12 dB), per-guest mute, volume, and stereo pan (`0x554C` and `/api/native/v1/audio/party`) without hearing its own microphone echoed back. Solo streams with default settings bypass the mixer with zero added latency or allocations.
- **Play on PC speakers (host couch mirror).** The session owner can mirror game audio to the PC's pre-stream physical speakers during a stream; a crash-safe recovery journal (`party-audio-recovery.json`) restores host speaker state cleanly on disconnect, session end, or crash, and virtual endpoints are never restored as the Windows default speaker.
- **Higher gyro polling for virtual Steam Controllers.** Virtual Steam Controller slots now request client accelerometer and gyroscope updates at 250 Hz (up from 200 Hz) to match the physical Steam Controller (2026) HID cadence, accept pre-arrival firmware attributes from clients, and log a single per-slot feedback summary when a controller disconnects instead of logging during gameplay.
- **Quieter All settings tabs.** Non-essential and automatic-by-default setting groups (such as Updates, Sleep and wake, Resolution and refresh rate, Codecs, Encoder, RTX HDR, RTX Video enhancement, Audio devices, Virtual speakers, Controllers, Couch menu, Library sync, Streams, WebRTC, and Compatibility) now start folded in place while keeping every customized group automatically expanded, leaving at most 9 open settings on any topic tab.

## Before 7.0

The notes up to 6.5.3 are on [a page of their own](RELEASE_NOTES_OLD.md), unchanged.

<a id="new-in-653"></a>[6.5.3](RELEASE_NOTES_OLD.md#new-in-653) · <a id="new-in-652"></a>[6.5.2](RELEASE_NOTES_OLD.md#new-in-652) · <a id="new-in-651"></a>[6.5.1](RELEASE_NOTES_OLD.md#new-in-651) · <a id="new-in-650"></a>[6.5.0](RELEASE_NOTES_OLD.md#new-in-650) · <a id="new-in-645"></a>[6.4.5](RELEASE_NOTES_OLD.md#new-in-645) · <a id="new-in-644"></a>[6.4.4](RELEASE_NOTES_OLD.md#new-in-644) · <a id="new-in-643"></a>[6.4.3](RELEASE_NOTES_OLD.md#new-in-643) · <a id="new-in-641"></a>[6.4.1](RELEASE_NOTES_OLD.md#new-in-641) · <a id="new-in-640"></a>[6.4.0](RELEASE_NOTES_OLD.md#new-in-640) · <a id="new-in-633"></a>[6.3.3](RELEASE_NOTES_OLD.md#new-in-633) · <a id="new-in-632"></a>[6.3.2](RELEASE_NOTES_OLD.md#new-in-632) · <a id="new-in-631"></a>[6.3.1](RELEASE_NOTES_OLD.md#new-in-631) · <a id="new-in-630"></a>[6.3.0](RELEASE_NOTES_OLD.md#new-in-630) · <a id="new-in-620"></a>[6.2.0](RELEASE_NOTES_OLD.md#new-in-620) · <a id="new-in-610"></a>[6.1.0](RELEASE_NOTES_OLD.md#new-in-610) · <a id="new-in-601"></a>[6.0.1](RELEASE_NOTES_OLD.md#new-in-601) · <a id="new-in-600"></a>[6.0.0](RELEASE_NOTES_OLD.md#new-in-600) · <a id="new-in-480"></a>[4.8.0](RELEASE_NOTES_OLD.md#new-in-480) · <a id="new-in-471"></a>[4.7.1](RELEASE_NOTES_OLD.md#new-in-471) · <a id="new-in-470"></a>[4.7.0](RELEASE_NOTES_OLD.md#new-in-470) · <a id="new-in-460"></a>[4.6.0](RELEASE_NOTES_OLD.md#new-in-460) · <a id="new-in-450"></a>[4.5.0](RELEASE_NOTES_OLD.md#new-in-450) · <a id="new-in-440"></a>[4.4.0](RELEASE_NOTES_OLD.md#new-in-440) · <a id="new-in-433"></a>[4.3.3](RELEASE_NOTES_OLD.md#new-in-433) · <a id="new-in-432"></a>[4.3.2](RELEASE_NOTES_OLD.md#new-in-432) · <a id="new-in-431"></a>[4.3.1](RELEASE_NOTES_OLD.md#new-in-431) · <a id="new-in-430"></a>[4.3.0](RELEASE_NOTES_OLD.md#new-in-430) · <a id="new-in-420"></a>[4.2.0](RELEASE_NOTES_OLD.md#new-in-420) · <a id="new-in-410"></a>[4.1.0](RELEASE_NOTES_OLD.md#new-in-410) · <a id="new-in-402"></a>[4.0.2](RELEASE_NOTES_OLD.md#new-in-402) · <a id="new-in-401"></a>[4.0.1](RELEASE_NOTES_OLD.md#new-in-401) · <a id="new-in-400"></a>[4.0.0](RELEASE_NOTES_OLD.md#new-in-400) · <a id="new-in-31110"></a>[3.11.10](RELEASE_NOTES_OLD.md#new-in-31110) · <a id="new-in-3119"></a>[3.11.9](RELEASE_NOTES_OLD.md#new-in-3119) · <a id="new-in-3118"></a>[3.11.8](RELEASE_NOTES_OLD.md#new-in-3118) · <a id="new-in-3117"></a>[3.11.7](RELEASE_NOTES_OLD.md#new-in-3117) · <a id="new-in-3116"></a>[3.11.6](RELEASE_NOTES_OLD.md#new-in-3116) · <a id="new-in-3115"></a>[3.11.5](RELEASE_NOTES_OLD.md#new-in-3115) · <a id="new-in-3114"></a>[3.11.4](RELEASE_NOTES_OLD.md#new-in-3114) · <a id="new-in-3113"></a>[3.11.3](RELEASE_NOTES_OLD.md#new-in-3113) · <a id="new-in-3112"></a>[3.11.2](RELEASE_NOTES_OLD.md#new-in-3112) · <a id="new-in-3111"></a>[3.11.1](RELEASE_NOTES_OLD.md#new-in-3111) · <a id="new-in-3110"></a>[3.11.0](RELEASE_NOTES_OLD.md#new-in-3110) · <a id="new-in-3100"></a>[3.10.0](RELEASE_NOTES_OLD.md#new-in-3100) · <a id="new-in-390"></a>[3.9.0](RELEASE_NOTES_OLD.md#new-in-390) · <a id="new-in-380"></a>[3.8.0](RELEASE_NOTES_OLD.md#new-in-380) · <a id="new-in-370"></a>[3.7.0](RELEASE_NOTES_OLD.md#new-in-370) · <a id="new-in-362"></a>[3.6.2](RELEASE_NOTES_OLD.md#new-in-362) · <a id="new-in-361"></a>[3.6.1](RELEASE_NOTES_OLD.md#new-in-361) · <a id="new-in-360"></a>[3.6.0](RELEASE_NOTES_OLD.md#new-in-360) · <a id="new-in-350"></a>[3.5.0](RELEASE_NOTES_OLD.md#new-in-350) · <a id="new-in-340"></a>[3.4.0](RELEASE_NOTES_OLD.md#new-in-340) · <a id="new-in-330"></a>[3.3.0](RELEASE_NOTES_OLD.md#new-in-330) · <a id="new-in-322"></a>[3.2.2](RELEASE_NOTES_OLD.md#new-in-322) · <a id="new-in-321"></a>[3.2.1](RELEASE_NOTES_OLD.md#new-in-321) · <a id="new-in-320"></a>[3.2.0](RELEASE_NOTES_OLD.md#new-in-320) · <a id="new-in-311"></a>[3.1.1](RELEASE_NOTES_OLD.md#new-in-311) · <a id="new-in-310"></a>[3.1.0](RELEASE_NOTES_OLD.md#new-in-310) · <a id="new-in-301"></a>[3.0.1](RELEASE_NOTES_OLD.md#new-in-301) · <a id="new-in-300"></a>[3.0.0](RELEASE_NOTES_OLD.md#new-in-300) · <a id="new-in-300-rc5"></a>[3.0.0-rc.5](RELEASE_NOTES_OLD.md#new-in-300-rc5) · <a id="new-in-300-rc4"></a>[3.0.0-rc.4](RELEASE_NOTES_OLD.md#new-in-300-rc4) · <a id="new-in-300-rc3"></a>[3.0.0-rc.3](RELEASE_NOTES_OLD.md#new-in-300-rc3) · <a id="new-in-300-rc2"></a>[3.0.0-rc.2](RELEASE_NOTES_OLD.md#new-in-300-rc2) · <a id="new-in-300-rc1"></a>[3.0.0-rc.1](RELEASE_NOTES_OLD.md#new-in-300-rc1) · <a id="new-in-300-beta1"></a>[3.0.0-beta.1](RELEASE_NOTES_OLD.md#new-in-300-beta1) · <a id="new-in-300-alpha3"></a>[3.0.0-alpha.3](RELEASE_NOTES_OLD.md#new-in-300-alpha3) · <a id="new-in-300-alpha2"></a>[3.0.0-alpha.2](RELEASE_NOTES_OLD.md#new-in-300-alpha2) · <a id="new-in-300-alpha1"></a>[3.0.0-alpha.1](RELEASE_NOTES_OLD.md#new-in-300-alpha1) · <a id="new-in-260"></a>[2.6.0](RELEASE_NOTES_OLD.md#new-in-260) · <a id="new-in-2513"></a>[2.5.13](RELEASE_NOTES_OLD.md#new-in-2513) · <a id="new-in-2512"></a>[2.5.12](RELEASE_NOTES_OLD.md#new-in-2512) · <a id="new-in-2511"></a>[2.5.11](RELEASE_NOTES_OLD.md#new-in-2511) · <a id="new-in-2510"></a>[2.5.10](RELEASE_NOTES_OLD.md#new-in-2510) · <a id="new-in-259"></a>[2.5.9](RELEASE_NOTES_OLD.md#new-in-259) · <a id="new-in-258"></a>[2.5.8](RELEASE_NOTES_OLD.md#new-in-258) · <a id="new-in-257"></a>[2.5.7](RELEASE_NOTES_OLD.md#new-in-257) · <a id="new-in-256"></a>[2.5.6](RELEASE_NOTES_OLD.md#new-in-256) · <a id="new-in-255"></a>[2.5.5](RELEASE_NOTES_OLD.md#new-in-255) · <a id="new-in-254"></a>[2.5.4](RELEASE_NOTES_OLD.md#new-in-254) · <a id="new-in-253"></a>[2.5.3](RELEASE_NOTES_OLD.md#new-in-253) · <a id="new-in-252"></a>[2.5.2](RELEASE_NOTES_OLD.md#new-in-252) · <a id="new-in-251"></a>[2.5.1](RELEASE_NOTES_OLD.md#new-in-251) · <a id="new-in-250"></a>[2.5.0](RELEASE_NOTES_OLD.md#new-in-250) · <a id="new-in-248"></a>[2.4.8](RELEASE_NOTES_OLD.md#new-in-248) · <a id="new-in-247"></a>[2.4.7](RELEASE_NOTES_OLD.md#new-in-247) · <a id="new-in-246"></a>[2.4.6](RELEASE_NOTES_OLD.md#new-in-246) · <a id="new-in-245"></a>[2.4.5](RELEASE_NOTES_OLD.md#new-in-245) · <a id="new-in-244"></a>[2.4.4](RELEASE_NOTES_OLD.md#new-in-244) · <a id="new-in-243"></a>[2.4.3](RELEASE_NOTES_OLD.md#new-in-243) · <a id="new-in-242"></a>[2.4.2](RELEASE_NOTES_OLD.md#new-in-242) · <a id="new-in-241"></a>[2.4.1](RELEASE_NOTES_OLD.md#new-in-241) · <a id="new-in-240"></a>[2.4.0](RELEASE_NOTES_OLD.md#new-in-240) · <a id="new-in-231"></a>[2.3.1](RELEASE_NOTES_OLD.md#new-in-231) · <a id="new-in-230"></a>[2.3.0](RELEASE_NOTES_OLD.md#new-in-230) · <a id="new-in-2221"></a>[2.2.21](RELEASE_NOTES_OLD.md#new-in-2221) · <a id="new-in-2220"></a>[2.2.20](RELEASE_NOTES_OLD.md#new-in-2220) · <a id="new-in-2219"></a>[2.2.19](RELEASE_NOTES_OLD.md#new-in-2219) · <a id="new-in-2218"></a>[2.2.18](RELEASE_NOTES_OLD.md#new-in-2218) · <a id="new-in-2217"></a>[2.2.17](RELEASE_NOTES_OLD.md#new-in-2217) · <a id="new-in-2216"></a>[2.2.16](RELEASE_NOTES_OLD.md#new-in-2216) · <a id="new-in-2215"></a>[2.2.15](RELEASE_NOTES_OLD.md#new-in-2215) · <a id="new-in-2214"></a>[2.2.14](RELEASE_NOTES_OLD.md#new-in-2214) · <a id="new-in-2213"></a>[2.2.13](RELEASE_NOTES_OLD.md#new-in-2213) · <a id="new-in-2212"></a>[2.2.12](RELEASE_NOTES_OLD.md#new-in-2212) · <a id="new-in-2211"></a>[2.2.11](RELEASE_NOTES_OLD.md#new-in-2211) · <a id="new-in-2210"></a>[2.2.10](RELEASE_NOTES_OLD.md#new-in-2210) · <a id="new-in-229"></a>[2.2.9](RELEASE_NOTES_OLD.md#new-in-229) · <a id="new-in-228"></a>[2.2.8](RELEASE_NOTES_OLD.md#new-in-228) · <a id="new-in-227"></a>[2.2.7](RELEASE_NOTES_OLD.md#new-in-227) · <a id="new-in-226"></a>[2.2.6](RELEASE_NOTES_OLD.md#new-in-226) · <a id="new-in-225"></a>[2.2.5](RELEASE_NOTES_OLD.md#new-in-225) · <a id="new-in-224"></a>[2.2.4](RELEASE_NOTES_OLD.md#new-in-224) · <a id="new-in-223"></a>[2.2.3](RELEASE_NOTES_OLD.md#new-in-223) · <a id="new-in-222"></a>[2.2.2](RELEASE_NOTES_OLD.md#new-in-222) · <a id="new-in-221"></a>[2.2.1](RELEASE_NOTES_OLD.md#new-in-221) · <a id="new-in-220"></a>[2.2.0](RELEASE_NOTES_OLD.md#new-in-220) · <a id="new-in-210"></a>[2.1.0](RELEASE_NOTES_OLD.md#new-in-210) · <a id="new-in-201"></a>[2.0.1](RELEASE_NOTES_OLD.md#new-in-201) · <a id="new-in-200"></a>[2.0.0](RELEASE_NOTES_OLD.md#new-in-200) · <a id="new-in-rc30"></a>[rc.30](RELEASE_NOTES_OLD.md#new-in-rc30) · <a id="new-in-rc29"></a>[rc.29](RELEASE_NOTES_OLD.md#new-in-rc29) · <a id="new-in-rc28"></a>[rc.28](RELEASE_NOTES_OLD.md#new-in-rc28) · <a id="new-in-rc27"></a>[rc.27](RELEASE_NOTES_OLD.md#new-in-rc27) · <a id="new-in-rc26"></a>[rc.26](RELEASE_NOTES_OLD.md#new-in-rc26) · <a id="new-in-rc25"></a>[rc.25](RELEASE_NOTES_OLD.md#new-in-rc25) · <a id="new-in-rc24"></a>[rc.24](RELEASE_NOTES_OLD.md#new-in-rc24) · <a id="new-in-rc23"></a>[rc.23](RELEASE_NOTES_OLD.md#new-in-rc23) · <a id="new-in-rc22"></a>[rc.22](RELEASE_NOTES_OLD.md#new-in-rc22) · <a id="new-in-rc21"></a>[rc.21](RELEASE_NOTES_OLD.md#new-in-rc21) · <a id="new-in-rc20"></a>[rc.20](RELEASE_NOTES_OLD.md#new-in-rc20) · <a id="new-in-rc19"></a>[rc.19](RELEASE_NOTES_OLD.md#new-in-rc19) · <a id="new-in-rc18"></a>[rc.18](RELEASE_NOTES_OLD.md#new-in-rc18) · <a id="new-in-rc17"></a>[rc.17](RELEASE_NOTES_OLD.md#new-in-rc17) · <a id="new-in-rc16"></a>[rc.16](RELEASE_NOTES_OLD.md#new-in-rc16) · <a id="new-in-rc15"></a>[rc.15](RELEASE_NOTES_OLD.md#new-in-rc15) · <a id="new-in-rc14"></a>[rc.14](RELEASE_NOTES_OLD.md#new-in-rc14) · <a id="new-in-rc13"></a>[rc.13](RELEASE_NOTES_OLD.md#new-in-rc13) · <a id="new-in-rc12"></a>[rc.12](RELEASE_NOTES_OLD.md#new-in-rc12) · <a id="new-in-rc11"></a>[rc.11](RELEASE_NOTES_OLD.md#new-in-rc11) · <a id="new-in-rc10"></a>[rc.10](RELEASE_NOTES_OLD.md#new-in-rc10) · <a id="new-in-rc9"></a>[rc.9](RELEASE_NOTES_OLD.md#new-in-rc9) · <a id="new-in-rc8"></a>[rc.8](RELEASE_NOTES_OLD.md#new-in-rc8) · <a id="new-in-rc7"></a>[rc.7](RELEASE_NOTES_OLD.md#new-in-rc7) · <a id="new-in-rc6"></a>[rc.6](RELEASE_NOTES_OLD.md#new-in-rc6) · <a id="new-in-rc5"></a>[rc.5](RELEASE_NOTES_OLD.md#new-in-rc5) · <a id="new-in-rc4"></a>[rc.4](RELEASE_NOTES_OLD.md#new-in-rc4) · <a id="new-in-rc3"></a>[rc.3](RELEASE_NOTES_OLD.md#new-in-rc3) · <a id="new-in-rc2"></a>[rc.2](RELEASE_NOTES_OLD.md#new-in-rc2)

## Install

- `rubylight-setup-2.1.0.exe` installs or upgrades the host, the `ApolloService` service, the virtual display and gamepad drivers, firewall rules and shortcuts, and can uninstall them. Settings, paired devices, the library and covers are kept.
- For a portable copy, extract `rubylight-2.1.0-windows-x64.zip` and open **Start Rubylight.exe**. The first launch offers to import a Vibepollo or Apollo profile and leaves the original untouched. Install the drivers separately in that case.
- These are unsigned test builds. Keep a copy of your configuration and the previous installer for rollback.

## Lower latency

- On supported AMD GPUs, captured frames are copied and converted on D3D12 compute queues, and AMF encodes from D3D12. This reduces waiting on the game's graphics queue. In the historical full AV1 HDR 1968×2184 120 fps comparison beside a heavy GPU load, the picture arrived 7-9 ms sooner, and 50 rather than 45 new pictures reached the client each second. Idle, it arrived about 0.6 ms sooner; encoding was already at the hardware limit (2.8-3.3 ms). `gpu_compute_conversion` (Settings › Capture) turns this off.
- Current defaults use WGC capture with guarded source-phase pacing, AMF `speed` quality, and a virtual display at twice the stream rate. The earlier Desktop Duplication comparisons remain in PERFORMANCE.md as historical measurements; explicit Desktop Duplication remains available.
- Video FEC uses 21-29% less CPU time than the C++ host, with identical output; encrypted packets avoid extra copies.

## Vibepollo 2.0 features

- Moonlight pairing (PIN and one-time PIN), per-device permissions, display modes and overrides, `/bitrate`, `/unpair`, and the virtual display, permission and frame limiter replies of Vibepollo.
- H.264, HEVC, AV1, HDR, 10-bit SDR, 4:4:4 where supported, PyroWave and VRR with Nonary's Moonlight client, and reference frame invalidation.
- Per-device virtual displays with exclusive, extended, primary and isolated layouts, golden layout restore and the restore hotkey.
- Steam library sync with covers, and streams that end when the Steam game exits. Playnite through Vibepollo's plugin (shipped in the package), including the fullscreen app. Lossless Scaling profiles and frame generation per app.
- Frame limiting through RTSS and NVIDIA profiles, NVIDIA Smooth Motion and RTX HDR.
- A new web console: overview with performance history, library with Steam and Playnite, devices, settings, logs, maintenance and API tokens.
- Tray notifications for pairing requests, new versions and an app starting, pausing, resuming and stopping, and "Check for updates" in the tray menu; release checks that skip streams.

Left out on purpose: WebRTC streaming, session history and host statistics pages, the SudoVDA fallback, and Linux and macOS hosting.

Details: [Features](../docs/features.md) for everything the host does, [PERFORMANCE.md](PERFORMANCE.md) for measurements and how to reproduce them.
