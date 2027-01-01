# Work

<a id="workstation-mode"></a>

[Rubylight docs](README.md) › [Everyday use](README.md#everyday-use) · [Getting started](getting-started.md) · [Configuration](configuration.md) · [Troubleshooting](troubleshooting.md)

For a Linux host, follow [Work on Linux](linux.md#work). The rest of this guide describes Windows.

Work runs approved apps in a separate Windows child session while someone else uses the PC. A paired Nightjar device connects over mutual TLS 1.3 (`rubylight-work/1`). Invited browsers open `/work/` over HTTPS and stream over WebRTC. Both see only the applications or child desktop shared with them.

**On this page:** [Prerequisites](#prerequisites) · [Guided setup in the console](#guided-setup-in-the-console) · [Manage access and sessions](#manage-access-and-sessions) · [Browser access (`/work/`)](#browser-access-work) · [Limits](#limits) · [FAQ](#faq)

## Prerequisites

Rubylight checks the following requirements on the PC before accepting connections.

- **Windows edition:** verified **Windows Pro**, **Windows Education**, or **Windows Enterprise**. Home editions are not supported.
- **Installed service and local sign-in:** Rubylight must run as the installed Windows service (`SYSTEM`) while a user is signed in to the local console session. The portable host cannot start Work.
- **Windows child sessions:** child sessions must be enabled before local sign-in, with no leftover child session active.
- **Password sign-in:** sign in to Windows with your password. After a sign-in with a PIN, face, fingerprint or smart card, Windows may not be able to open the child session.
- **Loopback RDP listener:** Windows Remote Desktop must own the loopback RDP listener.
- **Clipboard history and roaming off:** both **Clipboard history** and **Sync across your devices** must stay off under **Windows Settings → System → Clipboard** for isolated clipboard access.
- **Dedicated free TCP port:** choose an unused port outside Rubylight's streaming range (`47984–48010` by default). The guided setup defaults to **`55421`**.

Before opening the listener, Rubylight unwinds its recovery journal, opens an empty child session to verify the private display, encoder, input, audio, clipboard and device routes, then signs that child session out and confirms cleanup. If any check fails, Work stays off and **Work** in the console explains what needs attention. An approved application that can't be opened doesn't count as such: Work starts with the others, and **Work** names the one that is missing. After a restart of the PC, Rubylight starts before anybody has signed in, so it runs this check by itself about ten seconds after you sign in, as soon as the PC is unlocked and nothing streams or plays. That is one check for each sign-in: if you signed in with a PIN, face or fingerprint, **Work** then says that Windows needs your password. If Windows closes that empty session later than expected, Rubylight keeps asking until it is gone. Until then the PC counts as busy, so an update waits. While a second account is signed in, or nobody has signed in since a restart, Windows may not confirm it. Rubylight then waits until that account signs out or somebody signs in.

## Guided setup in the console

Work starts off. To enable it, open the console on this PC at **https://localhost:47990**.

1. Open **Work** in the console navigation.
2. Under **Setup**, select **Set up** (**Edit setup** once it is on). Four steps open:
   1. **PC checks** shows what’s missing. Review the proposed change before applying a fix, then select **Check again**. Some checks run only when you turn on Work.
   2. Under **Approved applications**, add up to **32** local programs (`.exe`). The **Apps** list lets devices start and close these programs. With **Control the whole desktop**, a device can also start other programs from Windows in **Full desktop**. End Work before updating them. **Choose a Microsoft Store app** also lists installed packages, with a reason beside any you can’t approve. See [Store apps](#store-apps) below.
   3. Optionally add up to **32** local **Shared folders** with read-only or read/write access. You can’t share a whole drive.
   4. Under **Picture and sound**, choose between **Approved applications** and **Full desktop**. **Isolated audio playback** needs verified virtual speakers that aren’t the PC’s default. **Isolated microphone** lets a device with **Microphone** permission use its microphone in Work. If you need a different TCP port, expand **Connection details**. The default is `55421`.
3. Choose **Enable & verify Work**. Rubylight checks the paths, permissions and port, then starts Work without restarting the service. **Save draft** keeps your setup for later. Once Work is on, choose **Save changes** after edits.

Shared-folder changes take effect immediately. Changes to the port, approved programs or capabilities wait until Work is idle.

### Store apps

Windows 11 24H2 and newer can start supported Store apps in Work. Older systems may refuse all of them. Rubylight checks when it starts. An approved app stays approved after a Store update and Work uses the new version on its next start.

Some apps share windows or data in ways Work can’t isolate. Calculator and Settings use a window that belongs to Windows. Notepad shares unsaved tabs between copies. These apps and Terminal stay unavailable in **Apps**. The list does not restrict what a device can run with control of the whole desktop.

An approved Store app shares its data with the copy at the PC. If that copy is open, Nightjar asks before opening another. Select it again to proceed. Some apps allow only one copy. Save first because a forced update can close both copies.

## Manage access and sessions

The **Work** page updates as devices and viewers come and go. It also shows **Work processes**, **Idle policy** and **Resource preference**. Choose **Balanced**, **Protect local gaming**, **Work priority** or **Custom** to decide how the PC shares resources.

On Android, Nightjar remembers the quality mode, resource profile and custom limits separately for each paired PC. These choices stay on the device. Change the stream limits on the PC under **Work → Resource preference**. While streaming, Nightjar shows the profile and limits the PC reports separately from your saved choices. The measured rate can be lower.

Every device starts with **no** Work access. This includes the first paired device and devices with **Everything** or **Host control**. Work uses your Windows account. Grant access only to trusted devices.

Under **Device access**, select **Edit access** for the paired device.

| Choice | What the device can do |
| --- | --- |
| **View** | Watch the windows or desktop you share. |
| **Control** | Use the keyboard and pointer in approved apps. In **Full desktop**, the device can see the desktop and use the approved program in front. |
| **Control the whole desktop** | Use the Start menu, taskbar and other windows in **Full desktop**. The device can run any program with your Windows account and access files available to that account. |
| **Full access** | Use approved apps and local features including files, clipboard, audio and a terminal. Control of the whole desktop requires a separate choice. |
| **Custom** | Choose individual permissions and review sensitive access. **Allow over the internet** always needs a separate choice here. |

On Windows, **Control the whole desktop** starts off for every device, including ones you already approved. Select **Control**, turn on **Control the whole desktop**, choose **Save access** and confirm the device on the PC itself. Check that the eight characters of its ID match in both windows, especially if two devices share a name. End any ordinary game stream and assistant control first. Only the paired controller gets this permission. Viewers and browser invitations never get it. You can turn it off and save immediately, even during a session. The PC releases held input and disconnects the device. Programs it started can keep running.

The presets keep **Require approval at this PC** on where supported. Review changes and choose **Save access**. Use **Clear all rights** and **Save access** to remove one device, or **Revoke all access** to remove all Work permissions.

- **Multi-app and optional Full desktop:** launch, switch, and close multiple approved applications concurrently on Nightjar Desktop and Android. Nightjar on a computer shows each program in a window of its own. On Android one window is shown at a time. A program you start from Nightjar comes to the front, and **Window 1 of 2, show the next one** in the application switcher goes on to the next. If the PC still runs Rubylight 8.1.0, select the program in the switcher once more when its window is open. Switching from app windows to **Full desktop** inside the child session requires explicit viewer consent whenever viewers are attached (either disconnect them or reauthorize the exact live audience).
- **No window open:** when the last window closes or is minimized, Nightjar shows **No window open in Work** and stays connected. Sound, clipboard and file transfers go on, and the next window that opens appears by itself.
- **Pinned input:** keyboard, pointer, native scroll wheel, and native stylus/pen input (`PT_PEN` pressure, tilt, barrel, and eraser) target only approved windows or the private desktop inside the child session. On Nightjar Desktop, **`Ctrl+Alt+Shift+R`** always releases input locally.
- **Clipboard and shared folders** support text up to 1 MiB in UTF-16, images up to 32 MiB, and file offers. Shared folders also support browsing, uploads, downloads, SHA-256 verification and resuming interrupted transfers.
- **Display sizing and orientation:** resize, scale (`100–500%` DPI), or rotate (`0°`, `90°`, `180°`, `270°`) the child session display directly from Nightjar Desktop, Android, or `/work/`.

### Choose what happens when you step away

The default **Preserve indefinitely** keeps applications and background jobs running after the last device disconnects. **Auto-detach idle attachments** disconnects remote devices after the chosen period of inactivity and leaves those applications running.

**End Work after idle timeout** signs out the private desktop. The timer starts when the last device leaves. Reconnecting stops the timer and leaving starts a new one. Save before leaving.

However Work ends, Windows sometimes needs longer to sign the session out. Rubylight then keeps asking until the session is gone. Until then the PC counts as busy, so an update waits.

**Disconnect on PC lock**, on at first, disconnects every device from Work as soon as somebody locks this PC, also through a stream of its desktop. Your programs stay open. Nightjar then says **The PC was locked.** and doesn't come back by itself. A permitted device can open Work again at any time, also while the PC is still locked; only a device that needs approval at the PC has to wait for the unlock. If you use **End Work after idle timeout**, its timer starts with the lock too. A lock that Windows starts by itself after a while without input disconnects nobody. The same goes for the sign-in after a screen saver or a dark display, and for Dynamic Lock or a lock from afar when the PC had no input in the 10 seconds before. Windows doesn't say which of them it was, so if you wake a dark display and press Windows + L within the first 3 seconds, or right after you ended a screen saver, devices stay connected, too.

### When the PC would fall asleep

While a device is connected and has Work in front, the PC doesn't fall asleep by itself. A minute after you leave Work, Windows' own sleep timer counts again; in a browser it takes ten minutes from your last input. On battery Windows' timer always counts. You can still put the PC to sleep yourself. Work and its programs are there again when it wakes.

### Copy text and pictures

With **Read clipboard** or **Write clipboard** granted and clipboard sync on in Nightjar, what you copy on one side can be pasted on the other. Nightjar shares the clipboard only while a Work window is in front. Something you copy in another app on your device goes to Work when you return to Work. Text and pictures that came from Work stay on your device's clipboard while another window is in front, so you can paste them there. Nightjar removes them when you leave Work: when you close it or disconnect, when the private desktop signs out, or when the PC takes back **Read clipboard**. They stay when you only turn clipboard sync off in Nightjar, and when the connection drops and Work offers to resume. If resuming fails although the PC answers, Nightjar removes them. On Android, switching to another app disconnects Work; a split screen or a file picker does not. Android lets an app clear the clipboard only while one of its windows is in front, so Nightjar may do it when you return to it.

Two things can keep a copy. On a computer, the last text or picture can stay on the clipboard if Nightjar crashes or is ended by force. And a program that keeps a clipboard history keeps what it has seen. Windows' own history and cloud clipboard leave out text from Work, but not pictures. In KDE's clipboard settings, **Prevent empty clipboard** puts the last entry back after Nightjar removed it.

### Send a file through the clipboard

On the controlling Nightjar device, open **Work → Files → Send file via clipboard** and choose a file. Rubylight requires both **Write clipboard** and **Write files** on that device. Nightjar sends only the selected file. Turning on text or image sync does not automatically send files.

In the other direction, copy a file in Work and accept its offer in Nightjar. Choose where to save it. The device needs both **Read clipboard** and **Read files**. Removing either required permission cancels the transfer.

### Invite a paired viewer

1. In the PC console, give the other paired device permission to view Work.
2. On the controlling device, open **Work → Overview** and choose **Invite viewer** (**Invite viewers** on Android). Choose **Invite** next to the device name. If it is missing, refresh the list and check the device’s view permission.
3. On the invited device, open the same PC in Nightjar and choose **Watch** within 60 seconds. Approve on the PC if prompted.

Viewers can watch the shared presentation. Only the device in control can send input or transfer files. Choose **Remove** next to a viewer to end that visit. To prevent later invitations, turn off the device’s view permission in the PC console.

### Move between devices

- Choose **Leave** to keep applications running. Choose **Resume** on a permitted device to return.
- To move Work to a new device, choose **Continue here** on that device. It needs **Control**. If the PC asks for approval, accept there. Once the move succeeds, the previous device can no longer send input.
- Choose **Hand off control** on the device in control. The next permitted device can then use **Resume**. A viewer must leave before requesting control.
- **Emergency disconnect** on the PC ends active Work connections. Until Rubylight restarts, new connections need approval at the PC. Saved permissions remain. To prevent a device from returning, revoke its access.

## Browser access (`/work/`)

Work can also be opened in a browser over an isolated WebRTC session at:

```text
https://<PC address>:47991/work/
```

`/work/` runs on the separate public/guest HTTPS listener (default TCP port `47991`, i.e. base port + 2), never on the admin console port (the console port returns `404` for `/work/`). It is isolated from the console, `/play/`, and `/guest/`: admin console cookies and gaming invite links cannot open it.

On the controlling Nightjar Desktop or Android device, open **Work → Overview → Invite browser**. Open the HTTPS address shown there on a trusted device, choose under **Length of visit** how long the visit may last (1 hour, 4 hours, 8 hours, 1 day or 7 days), then choose **Create code** in Nightjar. Nightjar remembers the choice for next time. With an older Rubylight on the PC, Nightjar offers 1 hour only. Use **Show code** or **Copy code** to enter it on that page. Keep the code separate from the address. Nightjar hides the code until you ask to see it and excludes copied invitation codes from automatic Work and gaming clipboard sync.

The code works once and must be used within an hour. The visit ends when the chosen time since the code was created is over. Viewing uses the invited presentation. Taking control requires approval on the PC; the browser must then connect within a minute. While the original device is still connected, open **Browser access** and choose **End browser access** to cancel the code or disconnect the browser. Closing Nightjar alone can leave a browser viewer connected until expiry. After control moves to another device, use emergency disconnect on the PC if needed.

- Authorization uses single-use expiring invite codes via `/work/auth` and signaling via `/work/signal` (`rubylight.work.v1`).
- Supports scoped viewer and locally approved control sessions with live video, isolated Opus audio playback, keyboard/pointer/scroll input, bidirectional text/image clipboard and file offers, shared-folder browsing and SHA-256 verified file transfer, single-panel display sizing, explicit viewer consent on Full desktop switches, and instant WebSocket cutoff on revocation.
- Open `/work/` over HTTPS so granted clipboard features run in a browser secure context.

## Limits

These limits apply to the Windows child session.

- **Displays.** You can change the resolution, scale (`100–500%`) and orientation of one virtual monitor while connected. You cannot add a second monitor.
- **Windows Presentation Foundation (WPF) apps.** In Work and background games, Windows marks the child session’s display as remote (`DISPLAY_DEVICE_REMOTE`). Some WPF apps then draw their windows on the CPU instead of the GPU. Menus and animations can stutter and CPU use can rise even when the stream is smooth.
- **Measuring frame rate.** Keep something moving for at least a minute. Look for **Work desktop fps** in the PC support log. It counts Windows Graphics Capture notifications, fresh captures, completed encodes and complete pictures sent to the controller. A notification can cover pictures that the worker never got to read. It does not measure how often Windows drew the desktop. The **Work video fps** line in Nightjar’s Android log counts pictures queued for decoding, decoded, sent to the screen surface and reported rendered by Android. An unavailable counter reads **unknown**. These are separate one-minute samples. Android can report rendering before the screen refreshes.
- **Moving pictures.** Work suits documents, code and terminals better than video and games. It starts at 1920 × 1080 and 60 fps. Choose from 1280 × 720 at 30 fps to 3840 × 2160 at 120 fps with **Resolution** and **Frame rate** in the setup, or **Match device** for the size of the screen you connect from. When a window on the desktop is too large for a smaller screen, Work keeps its size until you make that window smaller. An older Nightjar then starts at 1920 × 1080; its button under **Displays** matches the screen. The change applies the next time Work starts. The frame rate is an upper limit. Windows can supply fewer pictures even on a moving desktop. Work keeps the resolution and sends fewer pictures when the PC can’t keep up. Android can also keep its current screen refresh rate. At 30 fps in our test, a window that changes all the time showed about 30 pictures a second, also with **Isolated audio playback** on and with three such windows open at once. With Rubylight 8.1.0 it was 8 for one window, 6 with sound and 3 each with three windows, so update if Work feels slow. When one program opened a message, the others stood still for about 0.3 seconds, and that program for longer. Before you go back to an older version of Rubylight, end any background game. Set **Resolution** and **Frame rate** of Work to 1920 × 1080 and 60 fps too, or that version can't read Work's setup.
- **Audio.** You can listen to approved apps when playback is enabled. When **Isolated microphone** is enabled in setup, a device in control with **Microphone** permission can forward its microphone into Work through a private virtual capture endpoint; the host PC's physical microphone is never used.
- **A game at the same time.** Work and an ordinary game stream can run side by side, from two devices or from one. With **Isolated audio playback** on, a stream that switches the PC's sound to other speakers ends the Work session, because Windows' sound devices changed under it. Save your work first, or turn **Isolated audio playback** off to use both together.
- **Dialogs and menus.** A dialog such as **Save as** opens as a window of its own on your device. A program's own menus and tooltips aren't shown in app windows yet. In **Apps** and without whole-desktop control, while a classic Windows menu is open, for example after a right click in an older program, your next key press, shortcut or click only closes it. The one after that reaches the program again. The open list of a drop-down field shows only on the full desktop. Without whole-desktop control, scroll a long one with the wheel or the arrows of its scroll bar; dragging the scroll bar doesn't work yet. Lines that hang over the edge of the program's window can't be clicked yet; choose them with the arrow keys. In a program's own window, choose with the arrow keys or letters, then press `Enter`.
- **Full desktop.** With **Control the whole desktop**, click a window to bring it forward, drag its title bar to move it or drag an edge to resize it. Windows sends keys to the focused control. On Android, tap to click, hold and lift to right-click, drag to move and slide two fingers to scroll. Without this permission, only the approved program in front takes input. The first refused tap explains where to change access. The PC’s own desktop, sign-in screen, lock screen and Windows elevation prompts stay out of reach.
- **Keyboard.** Shortcuts, capital letters and characters such as `@` reach the window you're typing in. Programs that read the keyboard directly, mostly games, may not notice a held `Ctrl`, `Alt` or `Shift`. The Windows key opens Start only in Full desktop when this device has permission to control the whole desktop.
- **Controllers.** A program in Work that reads controllers itself, such as a game or a web page, can see the ones connected to this PC and those of its game streams, and can make them rumble. So a player's buttons can move that program. Work gets no keyboard or mouse input this way. Work cannot read a stream's **Xbox 360 (works without focus)** controller connected while **Games in the background** is on. Reconnect an existing controller to apply the change.
- **Administrator rights.** Install programs on the PC itself, not in Work. When a program in Work asks for administrator rights, Windows puts its question where no device can see or answer it, and Work stops. No device can open it again then: end it under **Work**, which closes its programs without saving.
- **Another account.** Work also stops when another account signs in or out on this PC, also with **Switch user** or through Remote Desktop. Rubylight can't end it then, so restart the PC, which closes its programs without saving.
- **Security keys.** WebAuthn and FIDO2 key forwarding is disabled pending verification with a physical key.

## FAQ

**Does Work show my local desktop?**
No. It streams approved applications (or, when explicitly enabled and confirmed, the isolated child desktop) inside the verified Windows child session while someone else uses or plays on the local desktop. The ordinary **Desktop** entry under **Games** shares the current Windows session.

**Can I work and play at the same time?**
Yes. Work has a Windows session of its own, so an ordinary game stream of the PC can start, run and end beside it, on the same device or on another one. Rubylight sends no controller input to Work, but Windows lets every program read the PC’s controllers, also one in Work. Read the notes about controllers and sound under [Limits](#limits) first.

**Do I need to edit a JSON file or restart the service to turn it on?**
No. Select **Work → Set up** in the console and choose **Enable & verify Work**.

**Why do isolation checks fail?**
Confirm you are on Windows Pro, Education, or Enterprise, running the installed Rubylight service (not portable), signed in locally with your password and with Windows child sessions enabled before sign-in, with no leftover child session, Windows Remote Desktop owning the loopback RDP listener, and both Windows clipboard history and roaming disabled. Use the repair buttons beside the checks in **Work** where offered, then **Check again**.

If the message says that Windows could not sign in to the child session, save your work, sign out of Windows and sign in again with your password, not with a PIN, face or fingerprint. If the sign-in screen offers no password, open **Windows Settings → Accounts → Sign-in options** and turn off **For improved security, only allow Windows Hello sign-in for Microsoft accounts on this device**, then sign out. The same message appears if child sessions were enabled after you signed in, and signing out and in again solves that too. Work requires a Windows account with a password.

If it names **Credential Guard**, a new sign-in changes nothing: Credential Guard keeps Windows from passing your sign-in on to the child session. Work can't start while it is on. Rubylight only reads whether Credential Guard is running and never changes it.

Work checks which service DLL Windows has configured for Remote Desktop. Another program can replace it while the listener still belongs to the same service. Rubylight only reads this setting. Code 516 means the local connection failed. Code 2055 means sign-in failed. After a restart, Work waits up to 20 seconds for Windows' Remote Desktop service. For a handshake failure, check the Windows System log for a Schannel event at the same time and share only its event ID and error code.

If a check stays blocked, record the check name and the message beside it. If the host log contains a `Workstation helper refused command` entry with `stage="open_err"`, include its `role`, `reason`, `step` and `status` with your report. For a sign-in failure with status 2055, include `extended_reason` if present. Windows may omit that extra detail. Rubylight then asks Windows' credential package itself and adds its answer as `credentials_status`: `0x8009030e` means that Windows found nothing from your sign-in that it could pass on. The entry `How this PC is signed in to` lists how you last signed in or unlocked, the kind of account and four Windows settings, all without names. For example, `owner_sign_in` means that Windows could not sign in to the child session, while `owner_microphone` points to the microphone route. A separate warning about shared audio devices can appear alongside a sign-in or display failure. You can share these fields without posting account names or the full log.

**Does background gaming use Work?**
Only if you turn it on. **Games in the background**, under **Work → Set up → Picture and sound** (choose **Edit setup** if Work is already on), lets a device play a game in a Windows session of its own while someone else uses the PC. It is off by default and needs Work switched on with at least one approved application, **Isolated audio playback** and Rubylight's gamepad driver. Then turn on **Stream in the background** for the device or the game ([background streaming](configuration.md#background-streaming)).

- One device plays at a time, with one controller, stereo sound and up to about 60 fps. A Work session and a background game can’t run at the same time.
- The game reads every controller it can see. So it stays closed while a controller is connected to the PC or used in another stream, also in one that was interrupted while its app is still running (quit that app then), and connecting one later ends it. So does a change of the PC's sound devices, and an ordinary stream to another device usually makes one when it starts and when it ends. Progress the game has not saved is lost. The one controller that is no obstacle is the [**Xbox 360 (works without focus)**](configuration.md#controllers) type of a stream at the PC: one that connects while **Games in the background** is on is kept to the programs at the PC, so it neither keeps the background game closed nor ends it. The game also closes if the graphics card stops answering for about 12 seconds. Mice and keyboards can come and go.
- The PC has to be unlocked when the game starts. Locking it later leaves the game running, and the PC stays awake while the device plays. A screen saver or lock rule that asks for the sign-in can lock the game's own session, though, and that ends the game.
- A device that lost its connection returns to the same game. If its picture has another size by then, the game keeps its own and the picture is scaled. After 10 minutes without the device, the game closes.
- Use Nightjar and a game that runs directly from its own `.exe` without extra options. Rubylight looks up that file for imported Steam games and for Playnite games whose last library sync named a program in the game’s folder. It starts only that file. Games that need a launcher or anti-cheat are unsupported. Keyboard, mouse and touch don't reach the game.
- If Rubylight can’t verify the program, try syncing the library again. If the game runs by itself, you can also choose its `.exe` under **Games → Add games → Choose a program**. Game folders skip games already listed by a launcher.
- The device gets the game's picture, sound and controller only. It can't reach the PC's clipboard, desktop or other programs.
- The **Work** page shows who is playing. Choose **Quit game** to close the background game. If the console says that a game doesn't close, save your work and sign out of Windows on the PC.

Without that switch these games stay closed, and the console doesn't let you turn on **Stream in the background**. For games it supports you can choose **Co-op helper** under **Settings → Games → Play together → Background game mode** instead ([background streams](nucleus-coop.md#background-streams)).
