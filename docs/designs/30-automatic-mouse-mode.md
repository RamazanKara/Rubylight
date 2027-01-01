# Item 30: Automatic mouse mode

Status: design for review, before implementation. Rebased on `origin/main` `bb70528fdb` (Rubylight 7.0.3, Nightjar 7.0.6). Builds on [host cursor shapes](../../client/docs/protocol/cursor-shape.md) (`0x5540`–`0x5542`) and reserves its additions in [`00-protocol-reservations.md`](00-protocol-reservations.md#9-item-30-automatic-mouse-mode).

The behaviour is a port of the contributor's own client-side cursor work for another host and client ([Nonary/vibeshine#367](https://github.com/Nonary/vibeshine/pull/367), [Nonary/moonlight-qt#30](https://github.com/Nonary/moonlight-qt/pull/30), [Nonary/moonlight-common-c#3](https://github.com/Nonary/moonlight-common-c/pull/3)), which was tuned through hardware testing in FPS, MMO, RTS and flight-sim titles. Only its client state machine is ported (credited in its module header, NOTICE, `rust/THIRD_PARTY.md` and the README credits). The wire format, the host side and the Android design here are Rubylight's own, built on the cursor shape protocol both apps already speak.

## 1. Summary and user experience

Today a Nightjar player picks a mouse mode, **Captured** for games or **Desktop pointer** for the desktop, and switches with Ctrl+Alt+Shift+M as they move between a game and the desktop. Desktop pointer also feels remote: the pointer is drawn locally only with the Local cursor setting, and games that capture the mouse do not work in it.

Automatic mouse mode does the switching for the player, the way a local mouse behaves:

- On the desktop, in a launcher or a game menu, the mouse is a **desktop pointer**. The pointer is drawn by Nightjar's own OS with the PC's cursor image, so it moves with no network delay, at its size in the video. It is confined to a game's window when the game confines it, as on the PC.
- When a game hides, locks or keeps re-centring its cursor, the next mouse movement **captures** the mouse and goes to the game as raw relative motion. The movement that triggers the switch already goes to the game as relative motion.
- When the game shows its cursor again (pause menu, inventory, the end of an MMO camera drag), the mouse is a **desktop pointer** again at once. The pointer appears where the game put its cursor. A held mouse button delays this until it is released, so a camera drag never ends in a jump.
- No timers: no hysteresis, minimum dwell or debounce anywhere in the switching.
- Ctrl+Alt+Shift+M switches to the other mode and **locks** it. A new Ctrl+Alt+Shift+A locks the current mode, or returns to automatic. Both chords can be changed like the other stream hotkeys. A short toast says what happened, and the statistics overlay has a **Mouse** line showing the current mode.

**Automatic** becomes the third **Mouse mode** choice and the default. On a PC that cannot report its cursor (any host without `CursorShapeVersion` 3, or a stream the host cannot separate the pointer for), Automatic behaves exactly as Captured does today, and the overlay line says why. Stock Moonlight clients and older Nightjar builds see no change.

## 2. Protocol and capability contract

`PROTOCOL_VERSION` is unchanged. **No new control message id** is allocated: version 3 of the cursor shape extension adds one request flag and a version 2 layout of `0x5542`. Clients that do not set the flag receive exactly what they receive today.

### 2.1 Advertising

| Surface | Today | Version 3 |
| --- | --- | --- |
| serverinfo `CursorShapeVersion` | `2` | `3`. A host that sends 3 also speaks 1 and 2. |
| DESCRIBE `a=x-rl-control` | `0x5540`, `0x5542` (unchanged rules, `cursor_shape_with` in `rust/host/stream/src/extensions.rs`) | unchanged |
| Nightjar `HostCapabilities` | `Feature::CursorShape` (`>= 1`) | new `Feature::AutomaticMouse` / Java `AUTOMATIC_MOUSE`, proven by `CursorShapeVersion >= 3` |

The client asks for automatic state only when the PC proves `Feature::AutomaticMouse` **and** this stream's DESCRIBE lists `0x5540` and `0x5542`.

### 2.2 `0x5540` request: flag bit 1

The 5-byte version 2 request gains `flags` bit 1, **state**. It is valid only with bit 0 (positions), and a version 2 host ignores it.

With bit 1 set, the host sends `0x5542` in the version 2 layout below instead of version 1. Shapes (`0x5541`) are unchanged.

In automatic mode the client sends one enable for the whole stream, with bits 0 and 1 set, and keeps it while it switches between relative and absolute input. Switching therefore never resets the host session or either side's shape cache.

### 2.3 `0x5542` version 2: cursor state (20 bytes)

| Offset | Size | Field | Rule |
| --- | --- | --- | --- |
| 0 | u8 | version | `2` |
| 1 | u8 | flags | bit 0 `VISIBLE`, bit 1 `CLIPPED`, bit 2 `COMPOSITED`; other bits 0 |
| 2 | u16 | x_norm | Hotspot X across the picture, `0..=65535`, as in version 1. While hidden: the last visible position. |
| 4 | u16 | y_norm | Hotspot Y, likewise |
| 6 | u16 | reserved | 0 |
| 8 | u32 | seq | One counter for every `0x5542` of the stream, whichever way it is sent (below) |
| 12 | u16 | clip_left | With `CLIPPED`: the leftmost hotspot X the clip allows, normalized like `x_norm`. 0 otherwise. |
| 14 | u16 | clip_top | Topmost Y, likewise |
| 16 | u16 | clip_right | Rightmost X **inclusive** (a 1×1 lock has `clip_left == clip_right`) |
| 18 | u16 | clip_bottom | Bottommost Y inclusive |

- **`VISIBLE`**: the OS shows a cursor on the streamed display.
- **`CLIPPED`**: Windows confines the cursor (`GetClipCursor` differs from the virtual screen). The clip is intersected with the streamed display, mapped with the same letterbox as positions and absolute input (`display_policy::letterbox`), and clamped to the picture.
- **`COMPOSITED`**: the cursor is in the video, because the host could not separate it from the picture for this frame. `VISIBLE`, `x_norm` and `y_norm` then come from Windows rather than from the capture (§4.4). A client draws no local cursor while it is set.
- **Every message carries the complete state.** A client applies a message only when `seq` is newer than the last one it applied (the wrapping comparison `session.rs` already uses), so the newest state always wins and nothing older is ever needed.
- **Delivery.**
  - A change of position alone is sent unreliable and unsequenced on channel 0, as version 1 is today.
  - A change of `VISIBLE`, `CLIPPED`, `COMPOSITED` or the clip rect is sent **twice with the same seq**: once unreliable, which is never queued behind a 64 KB `IMAGE` on the reliable channel, and once reliable, which cannot be lost. Whichever copy arrives first is applied, and the other is dropped by seq.
  - The first state after an enable goes the same two ways.
  - When the PC holds its cursor against the client's mouse input, an unchanged state goes again, unreliable under the next seq. That is when, after the client's input, a frame noted since shows a visible cursor that is not `COMPOSITED` where none of the client's latest 16 absolute positions put it (3 picture pixels or 0.25 % of the longer side), or the input was relative. A game that puts its cursor back on one spot before each read (re-centring) would otherwise look still, and recentring detection needs repeated host moves (§4.1). The host makes this call, not the client, because no network delay sits between its input and its frames: a short memory is enough, as in the reference host. An echo of the client's own input, or a frame from before it, is never sent again.
- **Validation.** This follows Rubylight's convention plus the stricter rules of the reference client library.
  - A message is dropped when it is shorter than 20 bytes, its version is 2 with unknown flag bits or a non-zero reserved field, or `CLIPPED` comes with `clip_left > clip_right` or `clip_top > clip_bottom`.
  - Clip fields are ignored without `CLIPPED`.
  - A later version is read for these 20 bytes and the rest is ignored.
  - Dropped messages are logged at debug, once per session.

### 2.4 What stays the same

- `0x5541` keeps its 16 ms coalescing and its `HIDE` meaning ("draw no local cursor"). In automatic mode the client takes only images from it, never visibility, so its coalescing and its `HIDE_DELAY` debounce play no part in switching.
- Version 1 requests and version 2 requests without bit 1 are byte-identical to today, and so are their `0x5542` messages.
- `extension_tests.rs` keeps proving that a stock client sees an unchanged DESCRIBE. The serverinfo value changes from 2 to 3, which only Nightjar reads.

## 3. Architecture and layering

| Layer | Crate / path | Change |
| --- | --- | --- |
| Wire | `client/protocol/core/src/cursor_shape.rs` | `CursorState` (encode/decode/validate), `CURSOR_REQUEST_FLAG_WANT_STATE`, `SERVERINFO_VERSION = 3`; `fuzz.rs` coverage; `ids.rs` names `0x5542` "cursor position and state" |
| Host, pure | `rust/core/input-policy/src/client_cursor.rs` | `want_state` session; noted `separated` flag; clip and Windows cursor inputs; one seq; `take_state` returning the message plus whether it goes reliable too |
| Host, pure | `rust/core/media-policy/src/display_policy.rs` | `clip_in_picture(clip, display, stream)`: the letterbox mapping, clamped and inclusive |
| Host, Windows | `rust/windows/io/src/input/display_rect.rs` (beside `pointer_in_stream`) | `cursor_clip()` (`GetClipCursor` vs `SM_*VIRTUALSCREEN`) and `cursor_showing()` (`GetCursorInfo`) |
| Host, wiring | `rust/host/stream/src/stream/control/clipboard.rs` → new `control/cursor.rs` | Cursor sends move out of the clipboard handler. The control thread reads the clip and Windows' cursor once per pass for a state session and sends state messages both ways. |
| Host, frame path | `rust/host/stream/src/stream/video/run/encode.rs` | Passes the existing `separated` bool into the existing note. No other change on the frame path (§6.3). |
| Host, offer | `rust/core/media-policy/src/extensions.rs` | `CursorShapeVersion` 3 |
| Client engine | `client/protocol/gamestream/src/control/{messages,session,events}.rs` | Sends bit 1 when wanted; `ControlEvent::CursorState`; the existing seq filter |
| Shared policy | `client/protocol/policy/src/cursor_mode.rs` (new) | The state machine, echo history and state classification (§4). Pure, explicit `now_ms`, unit tested. |
| Shared policy | `client/protocol/policy/src/{shortcuts.rs, http/capabilities*}`, `settings.toml` | Hotkeys, `Feature::AutomaticMouse`, the setting |
| Desktop | `client/protocol/desktop-media/src/stream/{controls,input,cursor,stats}.rs`, `desktop-config` | §5.1 |
| Android | `client/protocol/android/src/policy_input/` (JNI handle); `GameMouseInput`, `TrackpadPointer`, `HostCursorShapes`, `LocalCursorView`, settings | §5.2 |

- **Where the state machine lives (question 8).** It is one Rust module in `nightjar-policy`, used by both apps.
  - The desktop calls it directly on the main thread.
  - Android calls it through JNI on the UI thread, with a `MutexSlab` handle and primitive arguments only. This is the pattern `CompositorWatch` uses once a frame, `touchpadFrame` uses on every touchpad `MotionEvent`, and `usbFilterGameButtons` uses on every USB report. Every mouse packet already crosses JNI once, so one more primitive call per event is in line with existing practice. The Robolectric tests load the real native library, so the Java side is tested against the same code.
  - A Java port kept equal through `tests/traces` (the older pattern in `policy/src/lib.rs`) is not needed.
- **Host threads.** All new host work runs on the ENet control thread, which already wakes at least every 8 ms while a peer is connected (`feedback_at`, `event_loop.rs`) and already calls `GetCursorPos` there (`Injector::pointer_in_stream`).
  - No new thread, no new wakeup and no capture change.
  - The one frame-path edit passes a bool the encode loop already computes.

## 4. State machine, switching, echo and hides

### 4.1 Policy (port of `cursormodepolicy.h`)

- **Inputs.**
  - The newest applied state: available, visible, composited, clip, picture size.
  - Host moves (§4.2).
  - Local mouse motion.
  - Buttons held.
  - Lock and unlock.
  - `now_ms` for the recentring window only.
- **Output.** `Decision { mode: Fallback | Absolute | Relative, source: Fallback | Automatic | Locked, next_update_ms }`, plus `awaiting_relative()`, `host_wants_relative()` and `clip_confines_cursor()`.
- **Host wants relative** when:
  - the cursor is not `VISIBLE`, or
  - it is clipped to a lock, meaning both sides under 10 % of the picture or under 32 stream pixels, or
  - it is being re-centred: three or more host moves within 300 ms land within 0.2 % of the picture (at least 2 px) of each other.

  These thresholds are the ones the reference reached through hardware testing.
- **Absolute → Relative** happens on the first local mouse motion in a focused, captured window after the host wants relative. The switch is made **before** that motion is sent, and the motion goes out as relative. Until the mouse moves, both modes send the same thing: clicks and the wheel reach the game even over the letterbox, as relative mode would send them. A hide that the next motion undoes (Windows hiding the pointer while typing, a video player) therefore grabs nothing until the mouse moves. Entering relative is never held for a mouse button, because MMO camera drags rely on it.
- **Relative → Absolute** happens on the state that makes the host stop wanting relative, or on the button release, once no button is held. No other condition and no delay.
- **Leaving Fallback** happens on the first state, or when availability returns. The client takes the state as it is.
- **Locks.**
  - M switches to the other mode and locks it.
  - A locks the current mode, or unlocks.
  - A lock lasts for the stream, including its automatic reconnects ("Recover interrupted streams"), and ends when the player quits.
- **`COMPOSITED`** never switches anything. The client holds its mode and hides its local cursor, because the video shows the PC's.
- **Confinement.** The client confines its local cursor to the mapped clip only when the cursor is `VISIBLE`, `CLIPPED`, the clip is not a lock and the cursor is not being re-centred, as in an RTS window.
  - A lock or a hidden cursor is never confined. Pinning the local cursor would stop the very motion that switches to relative, which is the MSFS cockpit-drag failure found in hardware testing.
  - Confinement is re-evaluated on every state, resize, mode switch and recentring expiry.
- **Following the host** is skipped while a switch to relative is pending. The warp's own motion would trigger the switch and send the warp distance to the game.

### 4.2 Echo suppression (question 2)

`0x5542` reports every move of the PC's cursor, including the ones the client caused with its own absolute input. The client tells them apart itself, so the host stays a plain reporter and the client stays host-neutral.

- **History.** The client records each absolute position it queues, normalized the way the wire normalizes positions, including those it queues in absolute input before the host's first state (a lock, or taking the mouse back in desktop pointer). The history holds up to 256 entries. It is cleared when relative input starts or ends, when the session ends, and on every followed host move.
  - It has **no time window**. Instead, when a report matches entry *k*, *k* and every entry older than it are dropped. Input is applied in order and the capture reports the newest position, so none of them comes back as an echo. A later report of *k*'s position is the host's own move, as when a game keeps putting its cursor back on a spot the client passed through (re-centring).
  - Count alone covers any round trip: a 1000 Hz mouse sends fewer than 256 positions in 250 ms, and the queue coalesces further.
- **Classification of a visible, not `COMPOSITED` state report R.**
  1. R is within tolerance of the local cursor: the two are in sync, and nothing happens.
  2. R is within tolerance of a history entry: it is the echo of a position still in flight. It is ignored and the history is pruned.
  3. Otherwise R is a **host move**. Recentring detection hears it. The local cursor follows it (in absolute mode, focused, cursor over the video, no switch pending, never the first state), and only a followed move clears the history.
- **Tolerance.** The larger of:
  - 3 stream pixels,
  - 0.25 % of the picture's longer side, or
  - 1.5 window units in stream pixels.

  This covers the rounding in the chain: client reference size → host stream size → desktop pixels → `SendInput` 0..65535 over the virtual desktop → capture → picture → u16, plus window-unit rounding of a warp on macOS points or a small window. A tolerance that is slightly too large costs nothing, because the local cursor is already within it. One that is too small makes echoes look like moves and pulls the cursor back, so the tolerance errs large.
- **The client's own warps** are not echoed back. The motion events a warp produces (`WIN_WarpMouse` emits one; Wayland gives SDL's own at once and the compositor's later, with an old time) are dropped by target, for every warp still on its way and not only the last, so none is sent or recorded.
- **Host warps.** A game placing its cursor, Windows' "snap to default button", someone at the PC, or another streaming client are all host moves, so the local cursor follows them.
- **Gamepad mouse emulation, computers.** The stick starts with relative packets, because a visible cursor doesn't tell a desktop from a game that turns its view with it and puts it back every frame. Once the host's cursor was seen to go along with the stick (`goes_along.rs`: three spans in a row, about 0.2 s), the stick moves the pointer here at once and sends absolute positions, like the mouse (`stick_pointer.rs`), and the host's reports are echoes.
  - A host that repeats an unchanged position while the stick is away from it has moved its cursor back: that is a host move, never an echo. The first host move under a held stick is followed once and the stick is relative again until the cursor goes along again. So it is while a game hides or locks the cursor (`cursor_mode/stick.rs`).
  - Once the stick has rested for 350 ms its echoes are forgotten. If the host's cursor is not where the stick left it by then, the stick is relative again.
  - X11 can't place a pointer it keeps inside a window, so the stick stays relative there while the pointer is confined.
- **Gamepad mouse emulation, Android, or a PC that reports no state.** The controller mouse sends relative packets. The host cursor moves without matching client positions, so the reports are host moves and the local cursor follows the gamepad.
- **Gamepad mouse speed.** It follows the picture's lines (1080 is the measure) only where the host's cursor is known to be a desktop's; elsewhere the stick may turn a game's view, whose speed has nothing to do with the picture.
  - This motion is not local mouse motion, so it never triggers the switch to relative.
  - If the mouse and the gamepad move at once, absolute input wins, as today.
- **Known gap.** When the PC letterboxes, that is when the PC's display aspect differs from the stream's (rare with Rubylight's virtual display), a position sent in the PC-side bars echoes clamped to the picture edge and is followed as a host move. The local cursor then sits where the PC's cursor really is.

### 4.3 Triggers and the warp target (question 3)

- **The switch inputs come from `0x5542` version 2 only.** It carries visibility, clip, composited state and position in one seq-ordered message, so whatever `0x5541` and `0x5542` channel ordering does, the policy never sees a mix of old and new.
- **The warp target on the return to absolute** is the position in the newest applied state. That is the state whose `VISIBLE` (or end of lock) ended relative mode, or a newer one.
  - The host re-reads the position on the frame where the cursor reappears, so the state that makes it visible carries the right position.
  - If its unreliable copy is lost, the reliable copy carries the same position and seq.
  - A later position-only report supersedes it, which is correct, since the PC's cursor really moved.
- **Hidden positions.** Positions stay frozen while the cursor is hidden. Relative mode sends no absolute input, so nothing depends on them.

### 4.4 Transient hides (question 4)

**Finding 1: Windows does not hide the cursor while it changes it.** A read-only probe outside the repository (Desktop Duplication on this host's output, plus a 1 ms `GetCursorInfo` poll) put a window under the pointer and made 150 `SetCursor` changes, cycling arrow, I-beam, hand, two resize arrows, cross and wait. The test ran on Windows 11 26200 with an RTX 4070 at 150 % scale.
- Desktop Duplication reported 166 pointer updates and **0** hidden frames.
- `GetCursorInfo` showed **0** hidden or NULL-handle samples.

`HIDE_DELAY`'s comment ("Windows hides the cursor for a moment while it changes it") was adopted from Moonlight V+ without a measurement in this repository.

**Finding 2: the hides clients do see come from the host itself, on the virtual display path.** The idd-push backend reports the pointer as **hidden while DWM draws it into the video** whenever separation is not active. Separation drops at:
- a mode commit,
- a swap-chain reassign,
- each new capture session until the driver re-arms,
- a hardware-cursor query error,
- a shape type the driver does not map.

In each case `CursorChannel::sync` calls `set_hidden()`, `encode_frame` notes `pointer = None`, and the client receives `HIDE` and `visible = false`. Cursors the hardware cursor cannot take (over 256 px) fall back to software composition, which IddCx reports as not visible. For automatic mode such a false hide would mean "switch to relative" on the next motion.

**Fix at the source, no latency cost.**
- When the frame's pointer is not separated, the host reports `COMPOSITED` and takes `VISIBLE` and the position from Windows instead: `GetCursorInfo` showing with a non-NULL handle, and `GetCursorPos` on the streamed display, read on the control thread.
- When the capture says hidden while Windows shows a cursor on the streamed display (a software-drawn cursor), the host also reports `VISIBLE | COMPOSITED`.
- Genuine hides (`SetCursor(NULL)`, `ShowCursor(FALSE)`, hiding while typing) read hidden in both sources and pass through unchanged, because automatic mode must follow them.
- No debounce is added anywhere.

**`HIDE_DELAY` (150 ms)** plays no part in automatic mode, neither in switching nor in showing or hiding the local cursor. It stays, unchanged, in the existing Local cursor and Captured overlay paths for now. Removing it there is a separate behaviour change, to make once a passive probe run with real apps (browser links, text fields, window edges, Explorer, a game menu) confirms finding 1 beyond `SetCursor`.

**Not verifiable on the test machine.** The virtual display driver path cannot be exercised here, because its driver may not be installed. The fix is pure logic over the existing `separated` flag and unit tested, but untested on hardware.

### 4.5 Captured mode's sprite overlay (question 6)

During a cursor session the host leaves the separated pointer out of the video in both modes. So whenever the client is in relative mode (automatic or locked) and the state is `VISIBLE` and not `COMPOSITED`, the client draws the existing overlay sprite at the reported position. This is the stand-in for the reference host compositing the cursor back into the video, and it is not only for locked Captured. It covers:
- a visible cursor that is locked or re-centred,
- a game that shows its cursor before a camera drag's button is released (the return is held),
- locked Captured, as Captured does today.

In automatic mode the sprite hides on the state at once, with no `HIDE_DELAY`. With the Captured setting, nothing changes.

### 4.6 Multiple clients (question 9)

- **Today's model already separates clients.**
  - Each client is its own session with its own `ClientCursor` (`session.rs:235`).
  - A session takes one control connection (`event_loop.rs:416`).
  - Leaving the pointer out applies to that session's copy of the picture (`encode.rs:297-309`), so other sessions keep the cursor in their video.
- **No ownership change is needed.** Two automatic clients each get their own state, and each sees the other's moves as host moves and follows them.
- **Limitation, documented.** Two people moving one PC cursor at once fight over it, as they do today. The single-owner rule within a session stays.

### 4.7 Reconnect matrix and lock order

| Case | Behaviour |
| --- | --- |
| Start, resume, auto-reconnect | Enable with bit 1, then the first state both ways, and the client takes it as is. A lock survives an automatic reconnect. |
| Focus lost / capture released (Z, menu) | As today: `set_capture(false)` disables the session and the host draws the cursor into the video. Automatic mode is unavailable until recapture, which re-enables and resyncs. No warps while unfocused. Input keeps the mode automatic mode had (a lock wins), so taking the mouse back in desktop pointer neither starts relative input nor warps the pointer: the client sends the pointer's position first, and the host's first state, still at the old place, is never followed. Without a mode yet, or when the picture's path blocks automatic mode, it falls back to Captured. |
| Host display switch (Ctrl+Alt+Shift+F1–F12) | `follow_output` also marks the state dirty, so the clip is remapped to the new display and sent both ways. |
| Capture restart | No frames are noted and the state holds. The next frame or control pass refreshes it. |
| Secure desktop / UAC | If `GetCursorInfo` or `GetClipCursor` fail (input desktop not joined), the last values are kept. The frame path still reports what Desktop Duplication sees. |
| Background stream | The host already removes clips for background streams (`window_placement.rs:159-180`), so none are reported. |

- **Lock order.** The host uses only the existing `ClientCursor` mutex, on the control and encode threads as today.
- **No host state is mutated.** The work is reads only, so no recovery journal is needed.

## 5. Clients

### 5.1 Desktop (SDL3)

- **Request.** In automatic mode, `cursor_mode_asked` asks for shapes, positions and state in both modes. The OS cursor versus the overlay sprite becomes a local choice per mode, so a switch sends nothing.
  - KMS direct scanout (no SDL cursor, no sprite) makes automatic unavailable.
  - So does the Local cursor debug setting turned off.
- **Entering relative** happens in the main loop, at the absolute branch of `Streaming::handle` (`input.rs:211`), not in `direct_motion`'s filter. That filter runs on SDL's raw-input thread under SDL's filter lock, and `SDL_SetWindowRelativeMouseMode` creates and joins that thread and flushes the queue, so it cannot be called there. The steps:
  1. The policy says switch.
  2. Peek the events already queued and sum the motion events' `xrel`/`yrel`, so nothing is lost to SDL's flush. The sum is split at each queued click or wheel turn.
  3. `set_capture` with `absolute = false`, which enables relative mode, then `direct_motion.set_active(true)`.
  4. Send the motion ahead of the first click through `direct_motion.send`. The motion queued behind a click is sent right after the main loop has handled that click (matched by its timestamp), so no motion overtakes a click.
  5. Further motion comes from the raw-input thread as today. A queued click still holds it back, as `direct_motion` does for any click waiting in the main loop.
- **Returning to absolute.**
  1. `SDL_WarpMouseInWindow(host position)` while still relative only moves SDL's internal position.
  2. `SDL_SetWindowRelativeMouseMode(false)` then warps the OS cursor there and flushes the motion queued by leaving relative mode.
  3. The one motion Windows reports for that warp is dropped by target.

  The host's cursor is already at the target, so nothing is sent.
- **Following host moves.** `SDL_WarpMouseInWindow` in absolute mode, with its motions dropped by target. Only when focused, with the mouse over the video, and with no switch pending.
- **Confinement.** `SDL_SetWindowMouseRect` with the mapped clip when `clip_confines_cursor()`, otherwise `NULL`. Relative mode ignores it anyway (`SDL_HINT_MOUSE_RELATIVE_MODE_CENTER`).
- **Held buttons.** The existing `mouse_down` tracking feeds `set_buttons_held` after each button event is sent, so a release reaches the PC before any switch.
- **Hotkeys, toast, overlay line.**
  - `Action::MouseMode` (M) flips and locks in automatic mode, and toggles as today otherwise.
  - New `Action::MouseModeLock` (A).
  - Toasts as in §1.
  - A **Mouse** line in the debug and statistics overlays (`stats.rs`).
- **macOS.** Window units are points, which the tolerance accounts for. The warp on return relies on SDL's Cocoa warp, which may briefly suppress local mouse events. This is checked on the contributor's Mac (§6.4).

### 5.2 Android (question 7): physical mouse

Android gives apps **no way to move the system mouse pointer**. When pointer capture is released, the pointer reappears where it was when capture began. The design asked for capture toggling with `PointerIcon.create`, which therefore cannot:
- warp to the game's cursor on the return,
- follow host moves (game warps, gamepad mouse), or
- confine the pointer to a clip.

Capture is also granted asynchronously, which breaks "switch before sending the first motion".

**Proposed:** keep pointer capture on with a physical mouse in automatic mode, and draw the PC's cursor on `LocalCursorView`. This is the Local cursor for mice that `TrackpadPointer` already implements (nightjar#229: `moveMouseBy` already sends absolute positions while the PC shows its cursor and relative motion while it hides it, without releasing capture). Automatic mode replaces its HIDE-driven choice with the shared policy:
- **Absolute.** Captured deltas, scaled by Mouse speed, move a local position clamped to the video and to the confining clip. `LocalCursorView` draws the host shape there with no round trip, at its size in the video, and absolute positions are sent.
- **Relative.** Deltas are sent as relative motion, and the first one triggers the switch, before it is sent.
- **Warp and follow.** The local position is set to the host position, and nothing is sent.
- **Relative with a visible host cursor.** `LocalCursorView` shows it at the reported position (§4.5).
- **Touch modes are unchanged.** So is Desktop pointer, which keeps its current path.

The cost against an uncaptured OS pointer:
- The sprite is drawn by the app, roughly one display frame behind the system pointer layer.
- Pointer acceleration is Nightjar's Mouse speed rather than the OS curve. Android's Desktop pointer already works this way.
- On ChromeOS, DeX or freeform windows the pointer stays inside the stream until Ctrl+Alt+Shift+Z, as in Captured today.

The alternative (uncaptured pointer with `PointerIcon.create`) is described in §8 for the decision.

- **Shortcuts.** M (`mouse_mode`) becomes available on Android as well (`On::Both`). This ends Android's old Ctrl+Alt+Shift+M menu chord, which `shortcuts.rs` kept "for one release": the existing rule drops an old chord another action owns. A (`mouse_mode_lock`) is new on both apps. Both chords can be changed in Stream hotkeys.
- **Overlay.** The Mouse line goes through `game.messages.status("mouse", …)`.

## 6. Settings and craft

### 6.1 The setting (question 5)

**Mouse mode: Captured, Desktop pointer, Automatic.** Automatic is the default. It behaves as Captured where the PC cannot report its cursor.

| | Desktop (`mouse_mode`, `MouseMode`) | Android |
| --- | --- | --- |
| Storage | New enum value `Automatic`; default `MouseMode::Automatic`. The key is unchanged. | The switch `checkbox_absolute_mouse_mode` cannot hold three values. New string key `list_mouse_mode` (`captured`, `desktop`, `automatic`), with the `touch_mode` pattern: the legacy switch is still written (Desktop pointer = on, the others off), so an older build that reads the profile keeps working, and `resolve` trusts the new key only when it agrees with the switch. |
| Existing profiles | A once-only migration flag, `mouse_mode_automatic_default_on` (`scope = "migration"`, like `auto_reconnect_default_on`), turns a saved `Capture` into `Automatic` once, because Captured was the old default, not a choice. PC, game and profile layers keep their explicit values. | Missing `list_mouse_mode`: switch on → `desktop`, otherwise → `automatic` (the default). |
| Downgrade | An older desktop build must not lose the whole file over an unknown `Automatic`. The settings loader's handling of unknown enum values is checked, and a lenient fallback to `Capture` is added if needed. | Covered by the legacy switch. |

- **No retired name is reused.** The Android switch stays in `WRITTEN_BY_PICKERS` as `TouchMode`'s switches do. `SettingsKeysTest`, `settings_catalog.rs`, `settings_catalog_parity.rs` and `test_generate_settings.py` cover the catalog changes.
- **Help text** (two sentences, all 15 languages): "Automatic captures the mouse when a game takes it and gives you a desktop pointer drawn by this device when the PC shows its pointer; on PCs that can't report their pointer it stays Captured. Pick Captured or Desktop pointer to keep one mode for every game."

### 6.2 Strings and docs

**New strings, in 15 locales via `tools/i18n.py`:**
- the Automatic choice and its help,
- 2 hotkey labels,
- 4 toasts,
- 5 overlay states: automatic desktop pointer, automatic captured, locked, unavailable on this PC, waiting for the PC.

**Docs in the same change:**
- `client/docs/protocol/cursor-shape.md`: version 3, and a fix to the stale "desktop requests shapes only in Desktop pointer" line.
- `docs/control-messages.md`
- `client/docs/{controls,settings,features}.md`, `PARITY-MATRIX.md`
- `rust/release/notes.d/` and `client/notes.d/` fragments (the repo assembles `rust/RELEASE_NOTES.md` from them at release time and keeps topic branches off it)
- the NOTICE entry for the policy port

### 6.3 Latency and performance

**Nothing is added to the default path. Automatic mode itself has no delays.**
- **Control-thread poll.** Clip and Windows-cursor changes that do not come with a frame (a clip set on a still cursor, the `COMPOSITED` fallback) are seen at the control loop's existing cadence of 8 ms or less. Frame-carried changes (visibility, position) are unchanged.
  - A clip alone never decides a switch from a hidden cursor, since hiding comes through the frame path immediately. Only a visible cursor locked with a tiny clip would wait up to 8 ms. **This is the one latency trade-off. A 4 ms pass for state sessions is the alternative.**
  - Cost: three user32 calls per pass. It is measured on the control thread in a release build and recorded in `rust/PERFORMANCE.md`.
- **Frame path.** One extra bool through an existing call in `encode_frame`. Encode-loop timing is measured before and after with Desktop Duplication on an RTX 4070, using the host timing reports (`0x5536`), and recorded in `rust/PERFORMANCE.md`.

## 7. Slices and verification

**Disjoint slices** (one branch, in this order; each list touches no other's files):
1. **Protocol.** `client/protocol/core/src/{cursor_shape.rs,fuzz.rs,ids.rs}`, contract tests in `client/protocol/client/tests/control_messages_contract.rs`, `docs/designs/00-protocol-reservations.md`.
2. **Host.** `rust/core/input-policy/src/client_cursor{.rs,/tests.rs}`, `rust/core/media-policy/src/{display_policy.rs,extensions.rs}`, `rust/windows/io/src/input/display_rect.rs`, `rust/host/stream/src/stream/control/{clipboard.rs,cursor.rs,event_loop.rs}`, `encode.rs`, `monitor_switch.rs`, `tests/host/tests/reconnect_tests/cursor_state_tests.rs` (scaffolded), `extension_tests.rs`, `tests/interop/tests/stream_control.rs`.
3. **Shared policy.** `client/protocol/policy/src/cursor_mode{.rs,/tests.rs}`, `shortcuts.rs`, `http/capabilities*`, `settings.toml` plus the generated files.
4. **Client engine.** `client/protocol/gamestream/src/control/*`, Android `extras.rs`/`lib.rs` capability plumbing.
5. **Desktop.** `client/protocol/desktop-media/src/stream/*`, `desktop-config/src/{config/enums.rs,config/migrate.rs,shortcuts.rs,strings/*}`, `desktop-ui` rows.
6. **Android.** `client/protocol/android/src/policy_input/*`, `jni_*`, the Java files in §5.2, `res/values*/`, the tests.
7. **Docs and notes.**

**Checks:**
- **Unit.**
  - The protocol: byte-exact vectors, truncation at every field, and fuzz.
  - `client_cursor`: separated/composited, clip changes, one seq, reliable marking, `follow_output`, an unchanged state sent again when the PC holds the cursor against the client's input and never for an echo.
  - `clip_in_picture`: letterbox, clamping, 1×1 lock, off-display clip.
  - `cursor_mode`: every case of `tst_cursormodepolicy`, plus echo classification and pruning (an acknowledged position coming back is a move), tolerance edges, `COMPOSITED` holding the mode, confinement, and a cursor put back on one spot capturing while the mouse moves.
  - Desktop: request flags, the switch sequence with a fake SDL.
  - Android: Robolectric for `GameMouseInput`/`TrackpadPointer` and the JNI wrapper; `SettingsKeysTest` and migration.
- **Loopback.**
  - A reconnect scenario: a v3 request gets version 2 states, with state changes both ways under one seq, and a cursor held on one spot against relative and absolute mouse packets goes again while the client's own position does not; a v2 request gets version 1 positions only.
  - `extension_tests.rs`: stock DESCRIBE unchanged.
  - `tests/interop`: Nightjar's engine applies states in seq order with a reordered unreliable copy.
- **Gates.** `python tools/arch_check.py`, `python tools/code_map.py check`, `tools\dev.ps1 check`, `python tools/generated_docs.py --check`, `python tools/i18n.py check`, `python client/scripts/generate-settings.py --check`.
- **Hardware.** A development host on the RTX 4070 PC (`--config-dir` profile and port of its own, Desktop Duplication capture) with the macOS client built by a fork-only CI branch, following the reference manual checklist adapted to Nightjar:
  - desktop and browser,
  - FPS,
  - menu ↔ gameplay ×10,
  - RTS confinement,
  - software-cursor game,
  - MMO drag start and end,
  - MSFS cockpit drag,
  - typing hide,
  - letterboxed window,
  - resize and fullscreen,
  - capture toggle,
  - locks,
  - gamepad mouse,
  - two clients,
  - reconnect,
  - stock Moonlight against this host,
  - this client against a version 2 host.
- **Not covered by this machine.**
  - The virtual display path (driver install not allowed here).
  - Android until a device with a mouse is available.
  - Passing tests are not a hardware result, and the PR says which were run.

## 8. Decisions for review

1. **Android approach (§5.2).**
   - Proposed: capture stays on, with the local cursor drawn by Nightjar.
   - Alternative: an uncaptured OS pointer with `PointerIcon.create`. It moves with the system pointer layer and the OS acceleration, and can leave the window on ChromeOS or DeX. It cannot warp on the return or follow host moves; after a relative stretch, the first motion moves the PC's cursor from where the game put it to the local pointer. It cannot confine to a clip, and its first motion after a hide goes out as absolute.
2. **Existing Captured users move to Automatic once** (both apps); Desktop pointer users keep Desktop pointer.
3. **Control-thread cadence for clip-only changes**: 8 ms (no new wakeups, proposed) or 4 ms.
4. **Android's old Ctrl+Alt+Shift+M menu chord** ends with this change.
