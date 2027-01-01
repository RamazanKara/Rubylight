# Second desktop

<a id="workstation-mode"></a>

[Rubylight docs](README.md) › [Everyday use](README.md#everyday-use) · [Getting started](getting-started.md) · [Configuration](configuration.md) · [Troubleshooting](troubleshooting.md)

For a Linux host, follow [Second desktop on Linux](linux.md#work). The rest of this guide describes Windows.

Second desktop runs approved apps in a separate Windows child session while someone else uses the PC. A paired Nightjar device connects over mutual TLS 1.3 (`rubylight-work/1`). Invited browsers open `/work/` over HTTPS and stream over WebRTC. Both see only the applications or child desktop shared with them.

**On this page:** [Prerequisites](#prerequisites) · [Guided setup in the console](#guided-setup-in-the-console) · [Manage access and sessions](#manage-access-and-sessions) · [Browser access (`/work/`)](#browser-access-work) · [Limits](#limits) · [FAQ](#faq)

## Prerequisites

Rubylight checks the following requirements on the PC before accepting connections.

- **Windows edition:** verified **Windows Pro**, **Windows Education**, or **Windows Enterprise**. Home editions are not supported.
- **Installed service and local sign-in:** Rubylight must run as the installed Windows service (`SYSTEM`) while a user is signed in to the local console session. The portable host cannot start the second desktop.
- **Windows child sessions:** they must be enabled, with no leftover child session active. Rubylight can enable them for you.
- **Your Windows account password** may be needed on this PC. If automatic sign-in fails, see [Windows password](#windows-password).
- **Remote Desktop:** it must be switched on in Windows, on its usual port 3389 and with Network Level Authentication, and Windows itself must own the listener. Rubylight can switch it on for you, and nothing else of it.
- **Clipboard history and roaming off:** both **Clipboard history** and **Sync across your devices** must stay off under **Windows Settings → System → Clipboard** for isolated clipboard access. Rubylight can switch both off for you.
- **Dedicated free TCP port:** choose an unused port outside Rubylight's streaming range (`47984–48010` by default). The guided setup defaults to **`55421`**.

Before opening the listener, Rubylight unwinds its recovery journal, opens an empty child session to verify the private display, encoder, input, audio, clipboard and device routes, then normally signs that child session out and confirms cleanup. If the check succeeds through Windows Security, the checked desktop stays open for your device. Stopping Rubylight can close it while it is still unused. If any check fails, the second desktop stays off and **Second desktop** in the console explains what needs attention. An approved application that can't be opened doesn't count as such: the second desktop starts with the others, and **Second desktop** names the one that is missing. After a restart of the PC, Rubylight starts before anybody has signed in, so it runs this check by itself about ten seconds after you sign in, as soon as the PC is unlocked and nothing streams or plays. It does so only for a Windows account that somebody turned the second desktop on with: for anybody else on the same PC, the second desktop waits until **Check again** is pressed while that account is signed in. That is one check for each sign-in. It never opens a window: if Windows wants your password, **Second desktop** says so and waits for your press. If Windows closes that empty session later than expected, Rubylight retries for a limited time. Until Windows confirms the session is closed, the PC counts as busy and an update waits. While a second account is signed in, or nobody has signed in since a restart, Windows may not confirm it. Rubylight then waits until that account signs out or somebody signs in.

## Guided setup in the console

Second desktop starts off. To enable it, open the console on this PC at **https://localhost:47990**.

1. Open **Second desktop** in the console navigation.
2. Under **Setup**, select **Set up** (**Edit setup** once it is on). Four steps open:
   1. **PC checks** shows each check. The issues appear above the setup in the order to resolve them. See [What’s in the way](#whats-in-the-way). Review the proposed change before applying a fix, then select **Check again**. Some checks run only when you turn on the second desktop.
   2. Under **Approved applications**, add up to **32** local programs (`.exe`). The **Apps** list lets devices start and close these programs. With **Control the whole desktop**, a device can also start other programs from Windows in **Full desktop**. End the second desktop before updating them. **Choose a Microsoft Store app** also lists installed packages, with a reason beside any you can’t approve. See [Store apps](#store-apps) below.
   3. Optionally add up to **32** local **Shared folders** with read-only or read/write access. You can’t share a whole drive.
   4. Under **Picture and sound**, choose between **Approved applications** and **Full desktop**. **Isolated audio playback** needs verified virtual speakers that aren’t the PC’s default. **Isolated microphone** lets a device with **Microphone** permission use its microphone on the second desktop. If you need a different TCP port, expand **Connection details**. The default is `55421`.
3. Choose **Enable & verify second desktop**. Rubylight checks the paths, permissions and port, then starts the second desktop without restarting the service. **Save draft** keeps your setup for later. Once the second desktop is on, choose **Save changes** after edits.

Shared-folder changes take effect immediately. Changes to the port, approved programs or capabilities wait until the second desktop is idle.

### Store apps

Windows 11 24H2 and newer can start supported Store apps on the second desktop. Older systems may refuse all of them. Rubylight checks when it starts. An approved app stays approved after a Store update and the second desktop uses the new version on its next start.

Some apps share windows or data in ways the second desktop can’t isolate. Calculator and Settings use a window that belongs to Windows. Notepad shares unsaved tabs between copies. These apps and Terminal stay unavailable in **Apps**. The list does not restrict what a device can run with control of the whole desktop.

An approved Store app shares its data with the copy at the PC. If that copy is open, Nightjar asks before opening another. Select it again to proceed. Some apps allow only one copy. Save first because a forced update can close both copies.

## Manage access and sessions

The **Second desktop** page updates as devices and viewers come and go. It also shows **Second desktop processes**, **Idle policy** and **Resource preference**. Choose **Balanced**, **Protect local gaming**, **Second desktop priority** or **Custom** to decide how the PC shares resources.

On Android, Nightjar remembers the quality mode, resource profile and custom limits separately for each paired PC. These choices stay on the device. Change the stream limits on the PC under **Second desktop → Resource preference**. While streaming, Nightjar shows the profile and limits the PC reports separately from your saved choices. The measured rate can be lower.

Every device starts with **no** second desktop access. This includes the first paired device and devices with **Everything** or **Host control**. The second desktop uses your Windows account. Grant access only to trusted devices.

Under **Device access**, select **Edit access** for the paired device.

| Choice | What the device can do |
| --- | --- |
| **View** | Watch the windows or desktop you share. |
| **Control** | Use the keyboard and pointer in approved apps. In **Full desktop**, the device can see the desktop and use the approved program in front. |
| **Control the whole desktop** | Use the Start menu, taskbar and other windows in **Full desktop**. The device can run any program with your Windows account and access files available to that account. |
| **Full access** | Use approved apps and local features including files, clipboard, audio and a terminal. Control of the whole desktop requires a separate choice. |
| **Custom** | Choose individual permissions and review sensitive access. **Allow over the internet** always needs a separate choice here. |

On Windows, **Control the whole desktop** starts off for every device, including ones you already approved. Select **Control**, turn on **Control the whole desktop**, choose **Save access** and confirm the device on the PC itself. Check that the eight characters of its ID match in both windows, especially if two devices share a name. End any ordinary game stream and assistant control first. Only the paired controller gets this permission. Viewers and browser invitations never get it. You can turn it off and save immediately, even during a session. The PC releases held input and disconnects the device. Programs it started can keep running.

The presets keep **Require approval at this PC** on where supported. Review changes and choose **Save access**. Use **Clear all rights** and **Save access** to remove one device, or **Revoke all access** to remove all second desktop permissions.

- **Multi-app and optional Full desktop:** launch, switch, and close multiple approved applications concurrently on Nightjar Desktop and Android. Nightjar on a computer shows each program in a window of its own. On Android one window is shown at a time. A program you start from Nightjar comes to the front, and **Window 1 of 2, show the next one** in the application switcher goes on to the next. If the PC still runs Rubylight 8.1.0, select the program in the switcher once more when its window is open. Switching from app windows to **Full desktop** inside the child session requires explicit viewer consent whenever viewers are attached (either disconnect them or reauthorize the exact live audience).
- **No window open:** when the last window closes or is minimized, Nightjar shows **No window open on the second desktop** and stays connected. Sound, clipboard and file transfers go on, and the next window that opens appears by itself.
- **Pinned input:** keyboard, pointer, native scroll wheel, and native stylus/pen input (`PT_PEN` pressure, tilt, barrel, and eraser) target only approved windows or the private desktop inside the child session. On Nightjar Desktop, **`Ctrl+Alt+Shift+R`** always releases input locally.
- **Clipboard and shared folders** support text up to 1 MiB in UTF-16, images up to 32 MiB, and file offers. Shared folders also support browsing, uploads, downloads, SHA-256 verification and resuming interrupted transfers.
- **Display sizing and orientation:** resize, scale (`100–500%` DPI), or rotate (`0°`, `90°`, `180°`, `270°`) the child session display directly from Nightjar Desktop, Android, or `/work/`.

### Choose what happens when you step away

The default **Preserve indefinitely** keeps applications and background jobs running after the last device disconnects. **Auto-detach idle attachments** disconnects remote devices after the chosen period of inactivity and leaves those applications running.

**End second desktop after idle timeout** signs out the private desktop. The timer starts when the last device leaves. Reconnecting stops the timer and leaving starts a new one. Save before leaving.

However the second desktop ends, Windows sometimes needs longer to sign the session out. Rubylight then keeps asking until the session is gone. Until then the PC counts as busy, so an update waits.

**Disconnect on PC lock**, on at first, disconnects every device from the second desktop as soon as somebody locks this PC, also through a stream of its desktop. Your programs stay open. Nightjar then says **The PC was locked.** and doesn't come back by itself. A permitted device can open Second desktop again at any time, also while the PC is still locked; only a device that needs approval at the PC has to wait for the unlock. If you use **End second desktop after idle timeout**, its timer starts with the lock too. A lock that Windows starts by itself after a while without input disconnects nobody. The same goes for the sign-in after a screen saver or a dark display, and for Dynamic Lock or a lock from afar when the PC had no input in the 10 seconds before. Windows doesn't say which of them it was, so if you wake a dark display and press Windows + L within the first 3 seconds, or right after you ended a screen saver, devices stay connected, too.

### When the PC would fall asleep

While a device is connected and has the second desktop in front, the PC doesn't fall asleep by itself. A minute after you leave the second desktop, Windows' own sleep timer counts again; in a browser it takes ten minutes from your last input. On battery Windows' timer always counts. You can still put the PC to sleep yourself. The second desktop and its programs are there again when it wakes.

### Copy text and pictures

With **Read clipboard** or **Write clipboard** granted and clipboard sync on in Nightjar, what you copy on one side can be pasted on the other. Nightjar shares the clipboard only while a second desktop window is in front. Something you copy in another app on your device goes to the second desktop when you return to the second desktop. Text and pictures that came from the second desktop stay on your device's clipboard while another window is in front, so you can paste them there. Nightjar removes them when you leave the second desktop: when you close it or disconnect, when the private desktop signs out, or when the PC takes back **Read clipboard**. They stay when you only turn clipboard sync off in Nightjar, and when the connection drops and the second desktop offers to resume. If resuming fails although the PC answers, Nightjar removes them. On Android, switching to another app disconnects the second desktop; a split screen or a file picker does not. Android lets an app clear the clipboard only while one of its windows is in front, so Nightjar may do it when you return to it.

Two things can keep a copy. On a computer, the last text or picture can stay on the clipboard if Nightjar crashes or is ended by force. And a program that keeps a clipboard history keeps what it has seen. Windows' own history and cloud clipboard leave out text from the second desktop, but not pictures. In KDE's clipboard settings, **Prevent empty clipboard** puts the last entry back after Nightjar removed it.

### Send a file through the clipboard

On the controlling Nightjar device, open **Second desktop → Files → Send file via clipboard** and choose a file. Rubylight requires both **Write clipboard** and **Write files** on that device. Nightjar sends only the selected file. Turning on text or image sync does not automatically send files.

In the other direction, copy a file on the second desktop and accept its offer in Nightjar. Choose where to save it. The device needs both **Read clipboard** and **Read files**. Removing either required permission cancels the transfer.

### Invite a paired viewer

1. In the PC console, give the other paired device permission to view the second desktop.
2. On the controlling device, open **Second desktop → Overview** and choose **Invite viewer** (**Invite viewers** on Android). Choose **Invite** next to the device name. If it is missing, refresh the list and check the device’s view permission.
3. On the invited device, open the same PC in Nightjar and choose **Watch** within 60 seconds. Approve on the PC if prompted.

Viewers can watch the shared presentation. Only the device in control can send input or transfer files. Choose **Remove** next to a viewer to end that visit. To prevent later invitations, turn off the device’s view permission in the PC console.

### Move between devices

- Choose **Leave** to keep applications running. Choose **Resume** on a permitted device to return.
- To move the second desktop to a new device, choose **Continue here** on that device. It needs **Control**. If the PC asks for approval, accept there. Once the move succeeds, the previous device can no longer send input.
- Choose **Hand off control** on the device in control. The next permitted device can then use **Resume**. A viewer must leave before requesting control.
- **Emergency disconnect** on the PC ends active second desktop connections. Until Rubylight restarts, new connections need approval at the PC. Saved permissions remain. To prevent a device from returning, revoke its access.

## Browser access (`/work/`)

Second desktop can also be opened in a browser over an isolated WebRTC session at:

```text
https://<PC address>:47991/work/
```

`/work/` runs on the separate public/guest HTTPS listener (default TCP port `47991`, i.e. base port + 2), never on the admin console port (the console port returns `404` for `/work/`). Console cookies and gaming invites cannot open Second desktop. Read [browser security](../SECURITY.md#browser-visits) before sharing access.

On the controlling Nightjar Desktop or Android device, open **Second desktop → Overview → Invite browser**. Open the HTTPS address shown there on a trusted device, choose under **Length of visit** how long the visit may last (1 hour, 4 hours, 8 hours, 1 day or 7 days), then choose **Create code** in Nightjar. Nightjar remembers the choice for next time. With an older Rubylight on the PC, Nightjar offers 1 hour only. Use **Show code** or **Copy code** to enter it on that page. Keep the code separate from the address. Nightjar hides the code until you ask to see it and excludes copied invitation codes from automatic second desktop and gaming clipboard sync.

The code works once and must be used within an hour. The visit ends when the chosen time since the code was created is over. Viewing uses the invited presentation. Taking control requires approval on the PC; the browser must then connect within a minute. While the original device is still connected, open **Browser access** and choose **End browser access** to cancel the code or disconnect the browser. Closing Nightjar alone can leave a browser viewer connected until expiry. After control moves to another device, use emergency disconnect on the PC if needed.

### Coming back to a visit

Use the same browser profile and the same HTTPS address. Reloading, reopening the tab or losing the connection leaves the original end time in place. The newest tab takes over. The page retries with longer pauses. Choose **Reconnect** if it stops. After 30 seconds away, taking control needs another yes on the PC. If the PC owner says no or does not answer, the PC waits a minute before asking again for this visit. Viewing still uses the presentation the owner shared.

The console and Nightjar show **Offline** next to visitors who are away. The owner can remove them immediately. **Continue here** in Nightjar takes back control from a browser that is away and ends that browser’s visit. Only a connected desktop with a heartbeat reply refreshes the 30 seconds.

Use **Leave** when you are done, especially on a shared computer. Closing the tab alone lets someone using your browser profile return. A new profile, clearing site data or closing the last private window means you need a new code. Ending the visit, revoking access, emergency disconnect or restarting the host also ends the right to return. The PC's lock and idle settings still apply. A lock that disconnects a live visitor also ends a paused visit.

- The page registers a new P-256 public key when it exchanges the code on `/work/auth`. Each connection to `/work/signal` (`rubylight.work.v1`) has three seconds to prove it holds the corresponding private key. Up to 16 connections can wait for proof, at most four from one address or IPv6 /64. The host checks a fresh challenge, its certificate fingerprint, the page origin, the visit, the role and the desktop generation. The browser keeps the non-exportable signing key in IndexedDB and a separate visit token in local storage.
- Supports scoped viewer and locally approved control sessions with live video, isolated Opus audio playback, keyboard/pointer/scroll input, bidirectional text/image clipboard and file offers, shared-folder browsing and SHA-256 verified file transfer, single-panel display sizing, explicit viewer consent on Full desktop switches, and instant WebSocket cutoff on revocation.
- Open `/work/` over HTTPS so granted clipboard features run in a browser secure context.

## Limits

These limits apply to the Windows child session.

- **Displays.** You can change the resolution, scale (`100–500%`) and orientation of one virtual monitor while connected. You cannot add a second monitor.
- **Windows Presentation Foundation (WPF) apps.** In the second desktop and background games, Windows marks the child session’s display as remote (`DISPLAY_DEVICE_REMOTE`). Some WPF apps then draw their windows on the CPU instead of the GPU. Menus and animations can stutter and CPU use can rise even when the stream is smooth.
- **Measuring frame rate.** Keep something moving for at least a minute. Look for **Work desktop fps** in the PC support log. It counts Windows Graphics Capture notifications, fresh captures, completed encodes and complete pictures sent to the controller. A notification can cover pictures that the worker never got to read. It does not measure how often Windows drew the desktop. The **Work video fps** line in Nightjar’s Android log counts pictures queued for decoding, decoded, sent to the screen surface and reported rendered by Android. An unavailable counter reads **unknown**. These are separate one-minute samples. Android can report rendering before the screen refreshes.
- **Moving pictures.** the second desktop suits documents, code and terminals better than video and games. It starts at 1920 × 1080 and 60 fps. Choose from 1280 × 720 at 30 fps to 3840 × 2160 at 120 fps with **Resolution** and **Frame rate** in the setup, or **Match device** for the size of the screen you connect from. When a window on the desktop is too large for a smaller screen, the second desktop keeps its size until you make that window smaller. An older Nightjar then starts at 1920 × 1080; its button under **Displays** matches the screen. The change applies the next time the second desktop starts. The frame rate is an upper limit. Windows can supply fewer pictures even on a moving desktop. The second desktop keeps the resolution and sends fewer pictures when the PC can’t keep up. Android can also keep its current screen refresh rate. At 30 fps in our test, a window that changes all the time showed about 30 pictures a second, also with **Isolated audio playback** on and with three such windows open at once. With Rubylight 8.1.0 it was 8 for one window, 6 with sound and 3 each with three windows, so update if the second desktop feels slow. When one program opened a message, the others stood still for about 0.3 seconds, and that program for longer. Before you go back to an older version of Rubylight, end any background game. Set **Resolution** and **Frame rate** of the second desktop to 1920 × 1080 and 60 fps too, or that version can't read the second desktop's setup.
- **Audio.** You can listen to approved apps when playback is enabled. When **Isolated microphone** is enabled in setup, a device in control with **Microphone** permission can forward its microphone into the second desktop through a private virtual capture endpoint; the host PC's physical microphone is never used.
- **A game at the same time.** the second desktop and an ordinary game stream can run side by side, from two devices or from one. With **Isolated audio playback** on, a stream that switches the PC's sound to other speakers ends the second desktop session, because Windows' sound devices changed under it. Save your work first, or turn **Isolated audio playback** off to use both together.
- **Dialogs and menus.** A dialog such as **Save as** opens as a window of its own on your device. A program's own menus and tooltips aren't shown in app windows yet. In **Apps** and without whole-desktop control, while a classic Windows menu is open, for example after a right click in an older program, your next key press, shortcut or click only closes it. The one after that reaches the program again. The open list of a drop-down field shows only on the full desktop. Without whole-desktop control, scroll a long one with the wheel or the arrows of its scroll bar; dragging the scroll bar doesn't work yet. Lines that hang over the edge of the program's window can't be clicked yet; choose them with the arrow keys. In a program's own window, choose with the arrow keys or letters, then press `Enter`.
- **Full desktop.** With **Control the whole desktop**, click a window to bring it forward, drag its title bar to move it or drag an edge to resize it. Windows sends keys to the focused control. On Android, tap to click, hold and lift to right-click, drag to move and slide two fingers to scroll. Without this permission, only the approved program in front takes input. The first refused tap explains where to change access. The PC’s own desktop, sign-in screen, lock screen and Windows elevation prompts stay out of reach.
- **Keyboard.** Shortcuts, capital letters and characters such as `@` reach the window you're typing in. Programs that read the keyboard directly, mostly games, may not notice a held `Ctrl`, `Alt` or `Shift`. The Windows key opens Start only in Full desktop when this device has permission to control the whole desktop.
- **Controllers.** A program on the second desktop that reads controllers itself, such as a game or a web page, can see the ones connected to this PC and those of its game streams, and can make them rumble. So a player's buttons can move that program. The second desktop gets no keyboard or mouse input this way. The second desktop cannot read a stream's **Xbox 360 (works without focus)** controller connected while **Games in the background** is on. Reconnect an existing controller to apply the change.
- **Administrator rights.** Install programs on the PC itself, not on the second desktop. When a program on the second desktop asks for administrator rights, Windows puts its question where no device can see or answer it, and the second desktop stops. No device can open it again then: end it under **Second desktop**, which closes its programs without saving.
- **Another account.** the second desktop also stops when another account signs in or out on this PC, also with **Switch user** or through Remote Desktop. Rubylight can't end it then, so restart the PC, which closes its programs without saving.
- **Security keys.** WebAuthn and FIDO2 key forwarding is disabled pending verification with a physical key.

## FAQ

**Does Second desktop show my local desktop?**
No. It streams approved applications (or, when explicitly enabled and confirmed, the isolated child desktop) inside the verified Windows child session while someone else uses or plays on the local desktop. The ordinary **Desktop** entry under **Games** shares the current Windows session.

**Can I work and play at the same time?**
Yes. The second desktop has a Windows session of its own, so an ordinary game stream of the PC can start, run and end beside it, on the same device or on another one. Rubylight sends no controller input to the second desktop, but Windows lets every program read the PC’s controllers, also one on the second desktop. Read the notes about controllers and sound under [Limits](#limits) first.

**Do I need to edit a JSON file or restart the service to turn it on?**
No. Select **Second desktop → Set up** in the console and choose **Enable & verify second desktop**.

<a id="whats-in-the-way"></a>
**What’s in the way, and what does the second desktop open without?**
**Second desktop** in the console lists everything in the way on this PC at once. Go through the list from top to bottom. If you had turned the second desktop on before, it checks by itself once you have signed in again with the same Windows account, also after a restart.

At the top stands what Rubylight can change in Windows by itself. Each line says what it does, and one press does exactly these:

- It allows a second Windows session beside yours. Windows may then ask for your [password](#windows-password).
- It switches Remote Desktop on. The Windows firewall stays as it is, so other PCs still can't connect. If the firewall already lets them, the line says so.
- It switches the clipboard history and the clipboard sync off for the account at the PC.

Rubylight never changes the firewall. It also never changes a company's policy, another Remote Desktop port or Network Level Authentication: **Second desktop** names these if they are in the way.

Below that stands what the second desktop opens without:

- **Sound.** If this PC can't keep the second desktop's sound apart from its own, the second desktop has none. When Windows plays through Steam's virtual speakers, **Use the PC's speakers again** names the speakers it switches to before it does. When the virtual speakers are missing or switched off and Steam is installed, **Add the virtual speakers** brings them back. Without Steam, the second desktop has no sound.
- **Microphone, shared folders and single programs.** One that is missing costs only itself.
- **Games in the background** stay off while the second desktop has no sound, or while a controller is connected to this PC.

<a id="what-goes-back"></a>
**What happens to Windows when I turn the second desktop off?**
Rubylight puts back what it changed: the second session, Remote Desktop, the clipboard history and the clipboard sync. The page names them beside **Turn off second desktop**. Something stays as it is if it was set that way before, if somebody has changed it since, or if somebody needs it by then, for example while a Remote Desktop connection is open or after the firewall was opened for it. The clipboard settings belong to one Windows account, so they go back once that account is signed in at the PC. Uninstalling Rubylight does the same and names what it couldn't put back. Your choice of speakers stays. So does what a version before this one changed, because it kept no note of it.

If you allowed the changes but never turned the second desktop on, they stay until you turn the second desktop on and off again or uninstall Rubylight. Before uninstalling, save any open documents and choose **End** on the second desktop. If Windows still has a session open, the uninstaller tells you which settings it left on.

<a id="windows-password"></a>
**Why does Windows want my password?**
Windows may need your password if you enabled the second session after signing in. When **Second desktop** asks for it, open the Rubylight console on this PC, sign in and choose **Enter the password**.

1. Press the button in the small Rubylight window on this PC.
2. In **Windows Security**, select or enter the Windows account you are using on this PC if needed. Enter that account’s password. A PIN won’t work here.
3. When the checks pass, your device can connect to the desktop that Windows just opened.

If Windows Security offers to remember your password, you choose whether to check the box. Windows manages any saved sign-in. Rubylight does not collect, log or save the password.

- **When Windows might ask again.** Reconnecting to the same desktop keeps its sign-in. Ending the second desktop and starting it again can require another password. After you sign out of Windows and back in, or restart the PC, Windows may be able to open Second desktop automatically.
- **Credential Guard** can prevent automatic sign-in. Rubylight checks whether it is running and leaves it as it is.
- **Starting from a device.** A device can tell you to confirm at the PC. It cannot open the password window.
- **If sign-in stops**, unlock the PC and check the Second desktop page. If you closed the window or ran out of time, wait a few seconds before trying again. Windows may let you correct a password in the same window.

**Why do isolation checks fail?**
Confirm you are on Windows Pro, Education, or Enterprise, running the installed Rubylight service (not portable), signed in locally and with Windows child sessions enabled, with no leftover child session, Windows Remote Desktop owning the loopback RDP listener, and both Windows clipboard history and roaming disabled. Use the buttons in the list in **Second desktop** where offered.

If the message says that Windows needs your password, choose **Enter the password** ([why](#windows-password)). If Windows still doesn't open Second desktop with the right password, restart the PC and try again. The second desktop requires a Windows account with a password.

second desktop checks which service DLL Windows has configured for Remote Desktop. Another program can replace it while the listener still belongs to the same service. Rubylight only reads this setting. Code 516 means the local connection failed. Code 2055 means sign-in failed. After a restart, the second desktop waits up to 20 seconds for Windows' Remote Desktop service. For a handshake failure, check the Windows System log for a Schannel event at the same time and share only its event ID and error code.

If a check stays blocked, record the check name and the message beside it. If the host log contains a `Workstation helper refused command` entry with `stage="open_err"`, include its `role`, `reason`, `step` and `status` with your report. For a sign-in failure with status 2055, include `extended_reason` if present. Windows may omit that extra detail. Rubylight then asks Windows' credential package itself and adds its answer as `credentials_status`: `0x8009030e` means that Windows found nothing from your sign-in that it could pass on. The entry `How this PC is signed in to` lists how you last signed in or unlocked, the kind of account and four Windows settings, all without names. For example, `owner_sign_in` means that Windows could not sign in to the child session, while `owner_microphone` points to the microphone route. A separate warning about shared audio devices can appear alongside a sign-in or display failure. You can share these fields without posting account names or the full log.

**Does background gaming use the second desktop?**
Only if you turn it on. **Games in the background**, under **Second desktop → Set up → Picture and sound** (choose **Edit setup** if the second desktop is already on), lets a device play a game in a Windows session of its own while someone else uses the PC. It is off by default and needs the second desktop switched on with at least one approved application, **Isolated audio playback** and Rubylight's gamepad driver. Then turn on **Stream in the background** for the device or the game ([background streaming](configuration.md#background-streaming)).

- One device plays at a time, with one controller, stereo sound and up to about 60 fps. A second desktop session and a background game can’t run at the same time.
- The game reads every controller it can see. So it stays closed while a controller is connected to the PC or used in another stream, also in one that was interrupted while its app is still running (quit that app then), and connecting one later ends it. So does a change of the PC's sound devices, and an ordinary stream to another device usually makes one when it starts and when it ends. Progress the game has not saved is lost. The one controller that is no obstacle is the [**Xbox 360 (works without focus)**](configuration.md#controllers) type of a stream at the PC: one that connects while **Games in the background** is on is kept to the programs at the PC, so it neither keeps the background game closed nor ends it. The game also closes if the graphics card stops answering for about 12 seconds. Mice and keyboards can come and go.
- The PC has to be unlocked when the game starts. Locking it later leaves the game running, and the PC stays awake while the device plays. A screen saver or lock rule that asks for the sign-in can lock the game's own session, though, and that ends the game.
- A device that lost its connection returns to the same game. If its picture has another size by then, the game keeps its own and the picture is scaled. After 10 minutes without the device, the game closes.
- Use Nightjar and a game that runs directly from its own `.exe` without extra options. Rubylight looks up that file for imported Steam games and for Playnite games whose last library sync named a program in the game’s folder. It starts only that file. Games that need a launcher or anti-cheat are unsupported. Keyboard, mouse and touch don't reach the game.
- If Rubylight can’t verify the program, try syncing the library again. If the game runs by itself, you can also choose its `.exe` under **Games → Add games → Choose a program**. Game folders skip games already listed by a launcher.
- The device gets the game's picture, sound and controller only. It can't reach the PC's clipboard, desktop or other programs.
- The **Second desktop** page shows who is playing. Choose **Quit game** to close the background game. If the console says that a game doesn't close, save your work and sign out of Windows on the PC.

Without that switch these games stay closed, and the console doesn't let you turn on **Stream in the background**. For games it supports you can choose **Co-op helper** under **Settings → Games → Play together → Background game mode** instead ([background streams](nucleus-coop.md#background-streams)).
