<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/wordmark-dark.png">
    <img src="docs/media/readme/wordmark-light.png" width="320" alt="Rubylight 8.1">
  </picture>
</h1>
<p align="center">
  <strong>Play your PC games on your TV, phone or handheld.</strong><br>
  A free, open-source Windows app that streams your games to <a href="client/README.md">Nightjar</a>, Moonlight or a browser.<br>
  <strong>Coming from Sunshine, Apollo or Vibepollo?</strong> <a href="docs/getting-started.md#coming-from-another-host">Your devices stay paired.</a>
</p>
<p align="center">
  <a href="https://github.com/RamazanKara/Rubylight/releases/latest"><img src="docs/media/readme/download.svg" width="228" height="44" alt="Download Rubylight for Windows"></a>
  <a href="#requirements"><img src="docs/media/readme/badges.png" width="320" height="44" alt="Windows x64 · Moonlight host · GPL-3.0"></a>
</p>
<p align="center">
  <a href="#get-started-in-three-steps">Get started</a> ·
  <a href="#new-in-81">What's new</a> ·
  <a href="#play-on-any-screen">Play</a> ·
  <a href="#workstations">Work</a> ·
  <a href="client/README.md">Get Nightjar</a> ·
  <a href="https://rubylight.de/">Website</a> ·
  <a href="docs/README.md">Guides</a> ·
  <a href="rust/RELEASE_NOTES.md">Release notes</a>
</p>
<p align="center">
  <a href="https://rubylight.de/"><img src="docs/media/readme/showcase.webp" width="960" alt="Rubylight’s Home while Redline streams to a phone at 120 fps, next to the page of another game in Nightjar on a phone."></a><br>
  <sub>Rubylight on the PC, Nightjar on the phone. The pictures on this page show a demo library and simulated readings.</sub>
</p>

- **Your games on every screen in the house.** Phones, tablets, handhelds, TVs, other computers, or a browser. Up to 8K, or 4K at 120 fps with HDR, as far as your graphics card, network and screen allow.
- **A picture that fits the device.** On Windows 11, each device can get a virtual display of its own, in its own shape and refresh rate. Your monitors come back afterwards.
- **One PC, two people.** One plays at the desk while the other works in their own Windows desktop from a laptop, tablet or browser.
- **Free, without an account.** Rubylight has no cloud service. [What it sends over the network](docs/privacy.md)

## Get started in three steps

1. **[Download for Windows](https://github.com/RamazanKara/Rubylight/releases/latest) and run the installer.** It sets up the Windows service and the signed drivers for the virtual display and virtual controllers. Already using Sunshine, Apollo or Vibepollo? Replace it and keep your settings and paired devices, or [install alongside it](docs/getting-started.md#coming-from-another-host).
2. **Pair on your home network.** Open [https://localhost:47990](https://localhost:47990) on the PC and create your console account. Under **Devices**, select **Pair a device**. Scan the QR code with [Nightjar](client/README.md#download), or enter the 4-digit PIN another client shows.
3. **Start Desktop or a game.** Begin with 1080p60 without HDR to check picture, sound and controls, then go up. **Home** shows how the stream is doing.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-home-dark.webp">
    <img src="docs/media/readme/console-home-light.webp" width="49%" alt="Home when nothing streams, with Ready to play, the last game’s cover and a shelf of games.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-devices-dark.webp">
    <img src="docs/media/readme/console-devices-light.webp" width="49%" alt="The Devices page while a TV pairs, with a field for its PIN and a sample QR code for Nightjar.">
  </picture>
</p>

[Step-by-step setup](docs/getting-started.md) · [Pairing problems](docs/troubleshooting.md#moonlight-cannot-find-or-pair-with-the-pc) · [Black screen](docs/troubleshooting.md#black-picture-no-display-or-wgc-fails) · [Code signing policy](docs/code-signing-policy.md)

<details>
<summary>Installer and portable package names</summary>

Use the version number on the [latest download page](https://github.com/RamazanKara/Rubylight/releases/latest). The file names below show the version in this source tree. Its [release](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.2) page becomes available on publication.

- `rubylight-setup-8.1.2.exe` installs the Windows service and virtual display / gamepad drivers.
- `rubylight-8.1.2-windows-x64.zip` runs without installation. Extract the complete archive and open **Start Rubylight.exe**. Use an active monitor for the first stream.

</details>

<a id="new-in-81"></a>

## New in 8.1

- **Your game survives a dropout.** When a device loses its connection, its virtual display stays for up to a minute while Nightjar tries to come back. Some games used to close with it.
- **HDR in Elden Ring and similar games.** Some games keep their HDR option grey on a virtual display. Their page in the library now says what helps.
- **A controller that works while you use the PC.** Stream a game to a tablet and keep working at the desk. Choose the controller type **Xbox 360 (works without focus)** for that game or device.
- **Everyone with their own Steam account.** Choose an account for a device, and its Steam games start signed in with it. When the stream is over, Steam goes back to the account from before. [How it works](docs/configuration.md#steam-account-per-device)
- **The console in your language.** It comes in 15 languages, and so do the browser player and the guest page.
- **Play in the browser without a controller.** On a phone or tablet, **On-screen controls** puts sticks and buttons over the picture.
- **Help when a stream stutters.** **Graphics card check** tries your card, **Stream tips** names a better bitrate for a weak connection, and **AI troubleshooting** lets your own assistant read the measurements if you turn it on.
- **A new Nightjar.** It opens with your last game, and the menu over a running game is sorted anew. [See what changed there](client/README.md#new-in-81)

[All changes](rust/RELEASE_NOTES.md)

## Play on any screen

### Every device you have

[Nightjar](client/README.md) is the app made alongside Rubylight, for **Android, Android TV, Fire TV, Windows, Linux, Steam Deck, macOS, iPhone, iPad, Apple TV and LG TVs**. Moonlight works too, so you can keep the app you have.

<p align="center">
  <a href="client/README.md"><img src="client/docs/assets/readme/showcase.webp" width="920" alt="Nightjar on a computer and a phone, each with the game that is running."></a>
</p>

[Download Nightjar](https://github.com/RamazanKara/nightjar/releases/latest) · [Google Play](https://play.google.com/store/apps/details?id=com.butterpollo.client) · [Guide](client/README.md) · [Video tour](client/docs/assets/readme/nightjar-tour.mp4) · [Website](https://rubylight.de/nightjar/)

Easy to miss, and mostly off until you turn it on:

- **Copy on one side, paste on the other.** **Clipboard sync** in Nightjar's settings. The PC must allow the clipboard for that device.
- **Aim with your phone.** **Use device motion sensors** in Nightjar on Android, iPhone and iPad, for a controller without a gyro.
- **Talk in voice chat.** **Microphone forwarding** in Nightjar's audio settings. The PC needs Steam installed.
- **Use the device as a controller only.** On the PC, turn on **Remote Input app entry** (**Settings → Sound & controls → Input devices**), then choose **Remote Input** in Nightjar's library.
- **Start a game from your home screen.** **Create shortcut** on a game puts it on the Android home screen, the Windows desktop or in the Linux app menu.
- **Less banding in skies and gradients.** **10-bit SDR color** in Nightjar's video settings, for streams without HDR.

### Works with the client you already have

Rubylight speaks the Moonlight protocol. [Extras](docs/native-api.md) switch on only when an app says it supports them.

| Client | Platforms | What you get |
| --- | --- | --- |
| [Nightjar](https://github.com/RamazanKara/nightjar) ([website](https://rubylight.de/nightjar/)) | Android 7.1+, Android TV, Fire TV, Windows, Linux, Steam Deck, macOS, iOS, iPadOS, Apple TV, webOS | Everything on this page, as far as the device allows |
| [Moonlight](https://moonlight-stream.org) | Windows, macOS, Linux, Android, iOS, Apple TV, Xbox &amp; community ports | H.264, HEVC and AV1 in SDR or HDR, plus the Couch Menu (`L3 + R3`) |
| [Artemis](https://github.com/ClassicOldSong/moonlight-android) | Android | Virtual displays matched to the device |
| [Nonary’s Moonlight](https://github.com/Nonary/moonlight-qt) | Desktop (Moonlight-Qt fork) | PyroWave 4:4:4 &amp; DualSense controller speakers |
| Browsers &amp; Samsung TVs | WebRTC (`/play`, `/guest`, `/work`) | H.264, HEVC and AV1 with HDR, surround sound, controllers and on-screen controls ([WebRTC](docs/webrtc.md)) |

### In a browser, and with friends

On a borrowed laptop or a TV browser, open **`/play`** on your PC's address. Or send a friend a **`/guest`** link that runs out by itself, to watch or to play along. Both are off until you turn on **WebRTC server** (**Settings → Network → WebRTC**) and restart Rubylight.

<p align="center">
  <img src="docs/media/readme/browser-play.webp" width="49%" alt="The stream menu in the browser player over Redline, with sound, resolution, frame rate and codec.">
  <img src="docs/media/readme/browser-guest.webp" width="49%" alt="A guest named Sam playing Redline in a browser, with the controls and the stream’s figures at the top.">
</p>

You can also invite another paired device into a running game, move the game to another device with **Continue here**, or [set up co-op](docs/nucleus-coop.md) for up to four players, each with their own picture, sound and controller.

[Browser streaming](docs/webrtc.md) · [Guest links](docs/browser-guests.md) · [Play together](docs/play-together.md) · [Away from home](docs/play-anywhere.md)

### From the couch

- **A menu over the game, in every client.** Hold `L3 + R3`, or press `Ctrl+Alt+Backspace`. Night mode, headphone surround, privacy curtain, clips, stream preset, or quit the game. The PC draws it into the picture, so Moonlight shows it too.
- **Save the last two minutes.** **Instant replay & clips** keeps the last 30 to 120 seconds ready to save, without encoding them again. Off until you turn it on (**Settings → Picture → Stream DVR and clips**).
- **Pause a game that has no pause.** **Quick Suspend** holds supported single-player games, and refuses while anti-cheat runs. Off until you set **Settings → Games → Quick Suspend** to **Allow from devices**.
- **The game's cover instead of the desktop** while it starts, with **Settings → Games → Launch curtain**.
- **Wake, restart or shut down the PC** from the device. [Wake it from away](docs/play-anywhere.md#wake-the-pc-from-away)

<p align="center">
  <img src="docs/media/readme/couch-menu.webp" width="49%" alt="The host menu drawn over the demo game Redline, with the stream mode, Radeon settings, Stream preset, Night mode, Headphone surround in focus, Privacy curtain, Disconnect, End session and Quit game.">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-clips-dark.webp">
    <img src="docs/media/readme/console-clips-light.webp" width="49%" alt="The Clips page, with a replay buffer of 120 seconds ready to save and five saved clips.">
  </picture>
</p>

[Couch menu](docs/configuration.md#couch-menu) · [Clips](docs/configuration.md#stream-dvr-and-clips) · [Quick Suspend](docs/configuration.md#quick-suspend) · [Launch curtain](docs/configuration.md#launch-curtain)

## The console

You set Rubylight up in a browser, on the PC or on your phone. **Home** shows the running stream, **Games** your library, **Devices** who may do what. `Ctrl+K` finds any page or setting.

<p align="center">
  <a href="docs/media/readme/console-tour.mp4"><picture>
    <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: light)" srcset="docs/media/readme/console-stream-light.webp">
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/media/readme/console-stream-dark.webp">
    <img src="docs/media/readme/console-tour.webp" width="920" alt="A short film through the console, from the live stream and its details to one game’s settings, the main settings, pairing, the displays and saved clips.">
  </picture></a><br>
  <sub><a href="docs/media/readme/console-tour.mp4">Watch the tour (MP4)</a></sub>
</p>

**Your library fills itself** from Steam, Epic Games, Battle.net, EA app, Ubisoft Connect, GOG, Xbox, Microsoft Store, Playnite and ROM folders. Give a game its own bitrate, frame limit, display mode, controller type or graphics driver profile; everything else follows **Settings**.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-games-dark.webp">
    <img src="docs/media/readme/console-games-light.webp" width="49%" alt="The Games page, a wall of covers with the launcher under each game and two custom settings on Ashen Crown.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-game-dark.webp">
    <img src="docs/media/readme/console-game-light.webp" width="49%" alt="Ashen Crown’s page, with its cover and a maximum bitrate of its own that Reset to inherited removes.">
  </picture>
</p>

**Few settings to start with.** **Essentials** holds what most people change. On Windows 11 23H2 or later, the PC takes your screen's shape, ultrawide too, and changes back after the stream. During a stream, **`Ctrl+Alt+Shift+F1`** to **`F12`** switch between its displays.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-settings-dark.webp">
    <img src="docs/media/readme/console-settings-light.webp" width="49%" alt="The Essentials in Settings, with the stream preset, the virtual display, the monitors while streaming, sound and pairing.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-displays-dark.webp">
    <img src="docs/media/readme/console-displays-light.webp" width="49%" alt="Two monitors and a virtual display drawn to scale where Windows puts them, with the saved layout below.">
  </picture>
</p>

**See what a stream does.** **Stream details** charts the round trip, the bitrate and the time each step takes on the PC, and **Copy diagnostics** puts it all in the clipboard. **Sessions** keeps 90 days of streams. **Privacy curtain** blanks the PC's monitors while you play elsewhere.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-details-dark.webp">
    <img src="docs/media/readme/console-details-light.webp" width="49%" alt="Redline streaming to a phone, with charts of the network round trip, bitrate and host processing and a bar that shows where the time goes on the PC.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-sessions-dark.webp">
    <img src="docs/media/readme/console-sessions-light.webp" width="49%" alt="The Sessions page, a list of past streams with their length, picture, frame rate, bitrate and how they ended.">
  </picture>
</p>

[Games and apps](docs/everyday-use.md#games-and-apps) · [Display setup](docs/getting-started.md#virtual-displays-and-updates) · [Settings for one game or device](docs/configuration.md#settings-for-one-app-or-device) · [Measured latency](docs/performance.md)

## Workstations

**One PC, two people.** Someone plays at the desk. Someone else opens a code editor, a terminal and shared folders from a laptop, a tablet or a browser, in a Windows desktop of their own. The game keeps its focus; the other person's keyboard, mouse, clipboard and sound stay in Work.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-workstations-dark.webp">
    <img src="docs/media/readme/console-workstations-light.webp" width="920" alt="The Workstations page, with a PC that is ready, 4 passed checks and the Work access of three devices.">
  </picture>
</p>

1. **Set it up once.** It needs the installed service and **Windows Pro, Education or Enterprise**. **Workstations** in the console leads you through and checks the PC before it accepts a connection.
2. **Decide per device.** Pairing a device for games gives it no access to Work. **Edit access** allows viewing, control, the terminal, the clipboard, shared folders or sound, one by one.
3. **Connect from Nightjar or a browser.** Single app windows or the whole desktop. Apps keep running when you leave, and **Emergency disconnect** at the PC ends every session at once.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-access-dark.webp">
    <img src="docs/media/readme/console-access-light.webp" width="49%" alt="The Work access of a laptop, with switches for viewing, control, internet access and approval at the PC.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/console-active-dark.webp">
    <img src="docs/media/readme/console-active-light.webp" width="49%" alt="A running Work session with a laptop in control, a tablet watching, live measurements and the Emergency disconnect button.">
  </picture>
</p>

The ordinary **Desktop** entry shares your current Windows session instead. Work connections run over their own **TLS 1.3** connection, and both sides prove who they are. Forwarding of security keys (WebAuthn) stays off by default.

[Workstation Mode guide](docs/workstation-mode.md) · [Device permissions](docs/everyday-use.md#workstations) · [Games and Work in Nightjar](client/README.md#games-and-work)

## AI assistants

<a id="mcp-remote-computer-use"></a>

An assistant such as Claude, Codex or Cursor can use the PC, if you turn it on and approve each session. It connects through **`rubylight-mcp`**, a separate program, and gets a virtual display of its own where the display driver is installed. Move the mouse or press a key and it stops; **`Ctrl+Alt+Esc`** takes over at any time.

<p align="center">
  <a href="docs/media/readme/mcp-workstation-demo.mp4"><picture>
    <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: light)" srcset="docs/media/readme/console-mcp-active-light.webp">
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/media/readme/console-mcp-active-dark.webp">
    <img src="docs/media/readme/mcp-workstation-demo.webp" width="920" alt="A short film in which an AI assistant asks to use the PC, someone approves it, its actions are listed, and Take over stops it.">
  </picture></a><br>
  <sub><a href="docs/media/readme/mcp-workstation-demo.mp4">Watch the film (MP4)</a></sub>
</p>

<details>
<summary>Set it up, and what limits it</summary>

Turn on **Settings → Advanced → MCP computer use → Allow MCP Computer Use**. The page shows the configuration to copy and whether the takeover hotkey works. `rubylight-mcp --doctor` checks the connection.

```json
{
  "mcpServers": {
    "rubylight": {
      "command": "rubylight-mcp",
      "args": ["--target", "auto"]
    }
  }
}
```

- **You approve each session** at the PC before any input is accepted.
- **You always come first.** Your own mouse or keyboard pauses the assistant for 5 seconds by default and lets go of every key and button it held. After **Take over**, only someone at the PC can let it continue.
- **It is limited to 10 actions a second,** and the list of its actions leaves out what it copies.
- **Diagnostic tools stay out** unless you start the server with `--dev`, which is meant for isolated tests.

The same server also works with Nightjar on a computer ([setup](client/README.md)).

</details>

[Computer use guide](docs/mcp-computer-use.md) · [Let an assistant find out why a stream stutters](docs/ai-troubleshooting.md) · [`.mcp.json`](.mcp.json)

<a id="interactive-display-topology--blanket-host-defaults"></a>

## Under the hood

<details>
<summary>Displays, pacing, codecs, sound, controllers and network in detail</summary>

| Part | What it does |
| --- | --- |
| **Virtual display and capture** | Rubylight's display driver (`rubylight-vdisplay`) hands finished frames straight to the encoder and offers up to 1000 Hz. Monitors use Windows Graphics Capture, with Desktop Duplication as the fallback. |
| **Mouse pointer** | The pointer travels apart from the picture, so Nightjar and browsers draw it at the refresh rate of your screen. **Automatic mouse mode** changes between looking around in a game and pointing on the desktop. |
| **Smooth motion** | Fixed Grid pacing and Display Phase Lock line the capture up with your screen. [Real VRR](client/docs/real-vrr.md) follows the game on screens with variable refresh, and [Frame Warp](docs/frame-warp.md) shows a turn of the camera on the next refresh. [Follow a single frame](docs/timing-record.md) |
| **Codecs and HDR** | AMD Radeon through AMF, NVIDIA through NVENC, Intel through Quick Sync: H.264, HEVC and AV1. HDR10, HDR10+, HLG and Dolby Vision. 4:4:4 color, and [PyroWave](client/docs/pyrowave-decode.md) up to 8 Gbps for fast home networks. |
| **Sound** | Up to 7.1.4 Opus, lossless PCM, Dolby Digital and DD+. Sound of the game alone, separate sound per display, mixing for guests, and your device's microphone on the PC. |
| **Controllers, mouse and keyboard** | The virtual controller can be an Xbox, DualSense ([haptics and speaker](docs/dualsense-haptics.md)), DualShock 4, Switch Pro, Switch 2 Pro or Steam Controller. Windows sees a [real mouse and keyboard](docs/virtual-mouse.md). [USB forwarding](docs/usb-forwarding.md) is optional. |
| **Weak Wi-Fi and the internet** | Error correction repairs lost packets, the bitrate follows the connection, and a stream survives a change of network. Streams that leave your home network are encrypted when the device can do it, and [direct play over the internet](docs/internet-play.md) works without a VPN. |

</details>

## Requirements

| | Requirement |
| --- | --- |
| **Operating system** | Windows 10 or Windows 11, x64. Virtual displays need Windows 11 23H2 or later. Workstation Mode needs Windows Pro, Education, or Enterprise. |
| **Graphics** | AMD Radeon with AMF and AMD Software, or NVIDIA with NVENC and its graphics driver ([NVENC](docs/nvenc.md)). AV1 on Radeon needs an RX 7000 or RX 9000 series GPU or a Radeon 780M or 890M. |
| **Intel** | [Quick Sync](docs/quick-sync.md) probes supported codecs on an Intel GPU with its Intel graphics driver (automatic selection keeps AMD or NVIDIA preferred on multi-GPU PCs). See the [hardware matrix](docs/hardware-matrix.md) for codec availability and verification status. |
| **Network** | Local network, private VPN, or [direct internet play](docs/internet-play.md). Ethernet is recommended for the host. PyroWave works best on Gigabit Ethernet or Wi-Fi 6E/7. |
| **Client** | Any [Moonlight-compatible client](#works-with-the-client-you-already-have) or modern WebRTC browser. |

The [hardware matrix](docs/hardware-matrix.md) records what has been tested on each GPU generation, Windows version, and client, with evidence for each entry.

## Documentation

| Topic | Document |
| --- | --- |
| Installing, pairing, and the first stream | [Getting started](docs/getting-started.md) |
| Streaming isolated Windows apps | [Workstation Mode](docs/workstation-mode.md) |
| Remote AI control, guardrails, and standalone `rubylight-mcp` server | [MCP Computer Use](docs/mcp-computer-use.md) |
| Letting an AI assistant find the cause of a stream problem | [AI troubleshooting](docs/ai-troubleshooting.md) |
| Displays, HDR, codecs, audio, controllers, per-game settings, and every configuration key | [Configuration](docs/configuration.md) |
| Pairing, picture, colour, smoothness, and update problems | [Troubleshooting](docs/troubleshooting.md) |
| Complete feature list | [Features](docs/features.md) |
| Playing away from home | [Play over the internet](docs/internet-play.md) |
| Co-op, guests, and browsers | [Co-op](docs/nucleus-coop.md) · [Guests in the browser](docs/browser-guests.md) · [Browser streaming](docs/webrtc.md) |
| Camera turns on the client’s next refresh | [Frame Warp](docs/frame-warp.md) |
| Variable refresh rate | [Real VRR](client/docs/real-vrr.md) |
| Latency, smoothness, timings, and measuring your own setup | [Performance](docs/performance.md) · [Timing record](docs/timing-record.md) |
| Tested GPUs, Windows versions, and clients | [Hardware matrix](docs/hardware-matrix.md) |
| Internal host architecture | [Architecture](docs/architecture.md) |
| What the host sends over the network | [Privacy](docs/privacy.md) |
| Integrations | [HTTP API](docs/api.md) · [Native API](docs/native-api.md) · [Webhooks](docs/webhooks.md) |

[Documentation index](docs/README.md) · [rubylight.de](https://rubylight.de/)

## What players are saying

<details>
<summary>Read feedback from players</summary>

- *“The host latency on my RX 6900 XT is outstanding”* — **almosnagy**
- *“My Xbox Series X streaming at 4K120 HEVC HDR has been extremely stable.”* — **j-scrizz**
- *“Fantastic job! Host processing latency has never been this low 🎉.”* — **u/Short_Dimension7967**
- *“It's the lowest latency I got after testing a ton of hosts.”* — **u/LukasSTM**
- *“My encoding times are actually slashed in half which is incredible.”* — **u/astero-dax**
- *“Really liking this setup, thanks for giving AMD some love!”* — **duwial**
- *“Gameplay felt very smooth.”* — **j-scrizz**
- *“stream is running flawlessly.”* — **SirvanD**
- *“So far, I'm really enjoying my 9070 XT.”* — **RunAway189**
- *“You have been doing an awesome job putting time where it matters.”* — **mdahal**
- *“Runs amazing on my 6900XT. There is a noticable improvement in latency the host latency is now much better too.”* — **u/ChartFlashy6299**
- *“The difference was especially noticeable when streaming from work over Tailscale.”* — **u/Amaanx6191**
- *“I absolutely love what you have done here.”* — **u/AlphaLo**

</details>

## Building from source

The host builds with Rust 1.98.1 (GNU target) and MSYS2. The virtual display and virtual gamepad drivers also use Visual Studio with the Windows Driver Kit. Run these commands in a Visual Studio x64 developer PowerShell.

```powershell
git clone https://github.com/RamazanKara/Rubylight.git
cd Rubylight
git submodule update --init --recursive
.\rust\build.ps1 -FetchDependencies -Package
```

The [build guide](docs/building.md) lists the prerequisites, options, and outputs. The [developer guide](rust/README.md) describes the crates and how to run the host from source. Nightjar is developed in this repository under [`client/`](client) and released from [RamazanKara/nightjar](https://github.com/RamazanKara/nightjar) with its own version numbers. [Building Nightjar](client/docs/building.md) covers its toolchains.

## Support

Report problems in [GitHub issues](https://github.com/RamazanKara/Rubylight/issues/new/choose) and attach the support bundle from the console’s **Help** page. [Sponsorship](https://github.com/sponsors/RamazanKara) and [Buy Me a Coffee](https://buymeacoffee.com/RamazanKara) go towards a code signing certificate for the installer and the virtual display driver ([#55](https://github.com/RamazanKara/Rubylight/issues/55)).

## Project status

- Rubylight is developed on `main` for AMD Radeon GPUs with AMF, NVIDIA GPUs with NVENC, and Intel GPUs with Quick Sync codec detection. Nightjar is the matching client. Patch releases fix bugs and minor releases add features. The [release notes](rust/RELEASE_NOTES.md) list every change.
- Rubylight was called **Butterpollo** until October 2026. The executable (`butterpollo.exe`), the profile folder (`%ProgramData%\Butterpollo`), and the `BUTTERPOLLO_*` environment variables keep that name, so existing installations and scripts continue to work.

## Credits and license

Rubylight is licensed under **GPL-3.0**. Everyone who helped, with their GitHub names, is in [CONTRIBUTORS.md](CONTRIBUTORS.md).

**Pull request contributors** — thank you to everyone who contributed pull requests to Rubylight and Nightjar:
- **Wan Arif** ([@zerofltexx](https://github.com/zerofltexx)) for Apple TV (tvOS) support ([#284](https://github.com/RamazanKara/Rubylight/pull/284)), **Cliwen21** ([@cliwen21](https://github.com/cliwen21)) for iPhone Duo screens and fold-aware layouts ([#295](https://github.com/RamazanKara/Rubylight/pull/295)), **Karan Misra** ([@kidoman](https://github.com/kidoman)) for Apple CI runner retries and release verification ([#300](https://github.com/RamazanKara/Rubylight/pull/300)), and **harleybong** ([@harleybong](https://github.com/harleybong)) for webOS packaging, quit handling, build optimization, defaults, polling, and cover-blur memory improvements ([nightjar#388](https://github.com/RamazanKara/nightjar/pull/388)–[#393](https://github.com/RamazanKara/nightjar/pull/393)) and separate pairings for two hosts on one PC ([nightjar#406](https://github.com/RamazanKara/nightjar/pull/406)), **ouryuk** ([@ouryuk](https://github.com/ouryuk)) for direct HEVC display on the Raspberry Pi 5 ([#323](https://github.com/RamazanKara/Rubylight/pull/323)), and **stemyk8-ops** ([@stemyk8-ops](https://github.com/stemyk8-ops)) for the website's plain-text guide ([#330](https://github.com/RamazanKara/Rubylight/pull/330)).
- Also thank you to [@justin-delano](https://github.com/justin-delano), [@umbertomarotta](https://github.com/umbertomarotta), [@griff12](https://github.com/griff12), [@kobimx](https://github.com/kobimx), [@fpanizza1](https://github.com/fpanizza1), [@MarcAlmirallBertran](https://github.com/MarcAlmirallBertran), [@chakib-belgaid](https://github.com/chakib-belgaid), [@madesho](https://github.com/madesho), [@Sapd](https://github.com/Sapd), [@karsyboy](https://github.com/karsyboy), [@sparky3387](https://github.com/sparky3387), [@jtsorlinis](https://github.com/jtsorlinis), [@bclarke123](https://github.com/bclarke123), [@NanashiGIT](https://github.com/NanashiGIT), [@JordanBourgault](https://github.com/JordanBourgault), [@n8jadams](https://github.com/n8jadams), [@jevonlipsey](https://github.com/jevonlipsey), [@buldezir](https://github.com/buldezir), [@mayankvijay123](https://github.com/mayankvijay123), [@morka842](https://github.com/morka842), [@johonathan](https://github.com/johonathan), and [@hood](https://github.com/hood) for their merged pull requests.

Rubylight began as a fork of [Vibepollo](https://github.com/Nonary/Vibepollo) (whose native AMF encoder came from the same author, [#342](https://github.com/Nonary/Vibepollo/pull/342)); improvements made here remain GPL-3.0 and available for Vibepollo to adopt. Thanks to **Nonary** for Vibepollo, **ClassicOldSong** for Apollo, and **LizardByte and the Sunshine contributors**.

[License](LICENSE) · [NOTICE](NOTICE) · [Third-party components](rust/THIRD_PARTY.md) · [Project history](docs/butterpollo-cpp.md) · [Code signing policy](docs/code-signing-policy.md) · [Privacy](docs/privacy.md)

<details>
<summary><strong>Upstream ports &amp; third-party credits</strong></summary>

- The AMD encoder’s low-latency defaults, the statistical video FEC, and the encoder/FEC budget split draw on **qiin2333’s** and the contributors’ work in AlkaidLab’s Foundation Sunshine. The HDR10+ and HDR Vivid metadata writers, their GPU luminance statistics, and the HLG encoding curve are ported in part from **the Foundation Sunshine authors’** code (GPL-3.0), as are the BT.2446 Method B conversion of HDR desktops for SDR streams, AMD Direct Capture’s settings for capturing AMD Fluid Motion Frames, and per-app stream-menu commands and the settings backup and restore follow theirs. The per-app RTX HDR and RTX Video enhancement, and the HDR proxy RTX Video enhancement uses, follow their image enhancement design; the NVIDIA component and its adapter’s NGX set-up follow their native sideload components and TrueHDR adapter. Forcing NVIDIA’s Vertical sync on for virtual display streams follows theirs too.
- NVENC variable bitrate, fixed split counts and the frame budget guard follow Foundation Sunshine. NVENC high refresh mode follows the automatic pass selection in **the Foundation Sunshine authors’** [frame budget code](https://github.com/AlkaidLab/foundation-sunshine/blob/9a4542b42084c325a37f0565f40cf4bdc80f88e0/src/nvenc/frame_budget.cpp) (GPL-3.0).
- The NVIDIA encoder’s native YUV 4:4:4 input, its conversion layout, and capability check are ported from **LizardByte and the Sunshine contributors’** Sunshine (GPL-3.0), compared against Foundation Sunshine’s copy of the same path; the DSCP switch follows Sunshine’s.
- KosmicKrisp, the driver bundled in optional Vulkan builds of Nightjar for macOS, is by **LunarG and the Mesa contributors** (MIT); the Vulkan loader and SPIRV-Tools are by **The Khronos Group** (Apache-2.0).
- PyroWave and Granite are by **Themaister** (MIT); the PyroWave Moonlight protocol and clients are **joemossjr16’s** work.
- Nightjar's software AV1 fallback uses [rav1d](https://github.com/memorysafety/rav1d) by **VideoLAN, the dav1d authors and Internet Security Research Group** (BSD 2-Clause), with a [portable CDEF edge fix](rust/THIRD_PARTY.md#nightjar-software-av1-decoder).
- Composite DualSense haptics draw on **Nonary’s** Vibepollo protocol and its DualSense rumble-stop fix, **Chase Payne’s** libvirtualgamepad USB reports, and **HIDMaestro contributors’** composite descriptors.
- The Xbox 360 pad that works without focus rests on what **HIDMaestro’s contributors** and **Enrico Bühler’s** Punktfunk documented about XInput’s device interface (both MIT).
- PlayStation controller speakers for Nonary’s Moonlight and Nightjar’s speaker over Bluetooth follow **Nonary’s** speaker PCM format and **Chase Payne’s** Bluetooth audio reports in Nonary’s moonlight-qt, built on **mrFunkill’s** DualSense research.
- The virtual Steam Controller is **jlobue10’s** profile in Nonary’s libvirtualgamepad, and the host maps clients onto it as **Nonary’s** Vibepollo does; Nightjar’s Steam Controller (2026) Bluetooth LE support follows **jlobue10’s** Moonlight Android and Qt drivers (GPL-3.0), Linux `hid-steam`, SDL’s Triton driver (zlib), and `SteamController-Android` (MIT).
- The DualShock 4 on ViGEmBus follows **Nonary’s** Vibepollo, built on **LizardByte and the Sunshine contributors’** DualShock 4 emulation.
- The virtual Switch 2 Pro Controller follows **Alia5’s** libVIIPER, **Luiz Filipe Bandeira’s and the contributors’** Solstice, and **SDL’s** Switch 2 driver by **Sam Lantinga and the SDL contributors** (zlib).
- The DSU motion server speaks the protocol of **Jays2Kings’, Ryochan7’s, and schmaldeo’s** DS4Windows, with the settings and port of **the Foundation Sunshine authors’** server.
- Clipboard sync uses the control message frame of **qiin2333’s** Moonlight V+ (GPL-3.0), and Nightjar’s controller button hints follow **qiin2333’s** and the contributors’ Moonlight V+ PC (GPL-3.0).
- Nightjar’s Apple TV controller selection follows the extended-gamepad rule in [Moonlight iOS/tvOS](https://github.com/moonlight-stream/moonlight-ios) by **Cameron Gutman** and contributors (GPL-3.0).
- Nightjar’s MediaTek decoder keys, opt-in MediaTek Boost preset keys, opt-in immediate frame release (`releaseOutputBuffer(index, 0L)`), and opt-in Fast V-Sync cooperative pacing (`NanoPacer.java`) follow **ClassicOldSong’s** [Artemis](https://github.com/ClassicOldSong/moonlight-android) and **derflacco’s** [fork of it](https://github.com/derflacco/moonlight-android), [source branch and revisions](rust/THIRD_PARTY.md#nightjars-mediatek-decoder-keys-from-artemis-and-the-derflacco-fork) (GPL-3.0). The Android decoder CPU warm-up profiles also draw on **derflacco’s** work.
- Nightjar desktop predicts the display mode of Windows’ Fullscreen by the rule of **SDL’s** `SDL_GetClosestFullscreenDisplayMode`, by **Sam Lantinga and the SDL contributors** (zlib).
- Nightjar for Linux and macOS reads the GameSir G7 Pro 8K’s HID mode with **SDL’s** driver by **Sam Lantinga, chenzw, walle and XRenWu** (zlib).
- Nightjar’s upscalers use **AMD’s** [FidelityFX Super Resolution 1](https://github.com/GPUOpen-Effects/FidelityFX-FSR) (MIT) and **Qualcomm’s** [Snapdragon Game Super Resolution 1](https://github.com/SnapdragonGameStudios/snapdragon-gsr) (BSD-3-Clause).
- Nightjar’s Android Vulkan renderer and frame pacing are adapted from **MoreOrLessSoftware’s** [Moonlight-X](https://github.com/MoreOrLessSoftware/moonlight-android) (GPL-3.0).
- Nightjar’s per-controller gyroscope mapping and motion readings are ported from **jvanderv42’s** [Nightjar fork](https://github.com/jvanderv42/nightjar) (GPL-3.0).
- Nightjar’s automatic mouse mode switches between captured and desktop pointer input with **jtsorlinis’s** state machine from [Nonary’s moonlight-qt](https://github.com/Nonary/moonlight-qt/pull/30) (GPL-3.0).
- The virtual mouse and its Automatic / Virtual mouse / Injection choice follow **the Foundation Sunshine authors’** virtual mouse, and device touchpads use their touchpad packets; the virtual precision touchpad’s reports follow **Bingxing Wang’s (imbushuo)** [mac-precision-touchpad](https://github.com/imbushuo/mac-precision-touchpad) (MIT).
- Rubylight’s virtual display driver, zero-copy in-driver virtual display encoding pool, AU ring consumer, [shared GF(2^16) video FEC](client/protocol/wire/src/fec.rs), lossless Hi-Res PCM and loss-gated audio redundancy, certificate-bound SPAKE2 pairing, ChaCha20-Poly1305/AEAD media crypto, deterministic ABR simulator, acknowledged long-term reference repairs, and Nightjar’s post-loss reanchor gate adapt parts of **Enrico Bühler’s (unom)** [punktfunk](https://git.unom.io/unom/punktfunk) (MIT OR Apache-2.0, used under MIT).
- Rubylight’s virtual gamepad driver is adapted from **Chase Payne’s** [Nonary/libvirtualgamepad](https://github.com/Nonary/libvirtualgamepad) (MIT), including **jlobue10’s** Steam Controller (2026) profile.
- The bundled usbip-win2 installer is **Vadym Hrynchyshyn’s** (BSD-2-Clause); the control connection’s ENet transport is **Lee Salzman’s** (MIT), via rusty_enet.
- The web console and the couch menu are set in **the Figtree Project Authors’** [Figtree](https://github.com/erikdkennedy/figtree) (OFL-1.1); headphone surround uses the **University of York’s** SADIE II HRTF data (Apache-2.0).
- The virtual display driver’s vendored WDK bindings are **Microsoft’s** windows-drivers-rs (MIT OR Apache-2.0); its INF draws on **MolotovCherry’s** virtual-display-rs and **SudoVDA’s** control-device DACL.
- Nightjar’s audio-to-haptics scene modes draw inspiration from **AlkaidLab’s** moonlight-audio-haptics (Apache-2.0); its Razer Kishi waveform facts are **PeaSyo’s** documented wire format (AGPL-3.0, facts only).
- Nightjar’s rumble command for GameSir controllers rests on what **h0cheung’s** tb322fc-linux, **Diego Andrade Reyes’** Consolize (both GPL-3.0), **s1mptom’s** g8-lab (MIT), **Magniswerfer’s** padsquire (AGPL-3.0) and **JRobertoMA’s** G9 Control documentation (CC BY-SA 4.0) published (facts only).
- Which wired Xbox controllers have a Share button, and where Nightjar for Android finds it, comes from the Linux kernel’s **xpad** driver by **Marko Friedemann and its contributors** (GPL-2.0-or-later, facts only).
- Nightjar’s vibration frames for the Razer Kishi rest on what **Mokomis’** rumblebridge, **HapticBridge** (both MIT), **peterHPY’s** moonlight-vplus-r and **DELOS** (both GPL-3.0) published; one small function is adapted from DELOS.
- Quick Sync uses **Intel’s** [Video Processing Library](https://github.com/intel/libvpl) headers (MIT).
- The Windows child desktop and its diagnostic draw on **mattxslv’s** [Annex](https://github.com/mattxslv/annex) (MIT) with **ocr1n’s** launcher rework.
- Co-op and the optional background game helper run games through **SplitScreen.Me’s** [Nucleus Co-op](https://github.com/SplitScreen-Me/splitscreenme-nucleus) (GPL-3.0) and **Ilyaki’s** ProtoInput (MIT), which you download yourself; Rubylight neither bundles nor downloads them.

</details>

Windows releases after 4.7.1 are signed with a Certum code signing certificate for open-source developers (Open Source Developer Ramazan Kara); earlier releases are unsigned.

**Copying or building on this code?** Keep the copyright and license notices and credit RamazanKara as the original author, as the GPL-3.0 requires for notices and modifications. AI coding agents are asked to do the same and to tell their users; see [AGENTS.md](AGENTS.md).

The name Butterpollo came from a tester’s verdict: **“smooth as butter.”**

<sub>Thank you to everyone who opened pull requests, reported bugs, requested features, and tested builds; you are all in [CONTRIBUTORS.md](CONTRIBUTORS.md).</sub>
